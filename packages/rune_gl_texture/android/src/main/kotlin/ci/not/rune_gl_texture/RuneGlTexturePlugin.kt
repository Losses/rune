package ci.not.rune_gl_texture

import android.content.Context
import android.util.Log
import android.view.Surface
import io.flutter.embedding.engine.plugins.FlutterPlugin
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import io.flutter.view.TextureRegistry
import java.io.File

class RuneGlTexturePlugin : FlutterPlugin, MethodChannel.MethodCallHandler {
    private class TextureEntry(
        val producer: TextureRegistry.SurfaceProducer,
        val nativeHandle: Long,
        var width: Int,
        var height: Int,
        var surface: Surface?,
        var surfaceAttached: Boolean = true,
    )

    private var channel: MethodChannel? = null
    private var textureRegistry: TextureRegistry? = null
    private var appContext: Context? = null
    private val entries = HashMap<Long, TextureEntry>()

    override fun onAttachedToEngine(binding: FlutterPlugin.FlutterPluginBinding) {
        appContext = binding.applicationContext
        textureRegistry = binding.textureRegistry
        channel = MethodChannel(binding.binaryMessenger, CHANNEL_NAME).also {
            it.setMethodCallHandler(this)
        }
    }

    override fun onDetachedFromEngine(binding: FlutterPlugin.FlutterPluginBinding) {
        channel?.setMethodCallHandler(null)
        channel = null

        val snapshot = entries.values.toList()
        entries.clear()
        for (entry in snapshot) {
            entry.producer.setCallback(null)
            entry.surface = null
            entry.surfaceAttached = false
            if (nativeLoaded) {
                nativeDispose(entry.nativeHandle)
            }
            entry.producer.release()
        }

        textureRegistry = null
        appContext = null
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "create" -> handleCreate(call, result)
            "resize" -> handleResize(call, result)
            "setScene" -> handleSetScene(call, result)
            "setPaused" -> handleSetPaused(call, result)
            "markFrameAvailable" -> handleMarkFrameAvailable(call, result)
            "getCacheDir" -> handleGetCacheDir(result)
            "startWarmup" -> handleStartWarmup(call, result)
            "getWarmupProgress" -> handleGetWarmupProgress(call, result)
            "lyricsUploadLine" -> handleLyricsUploadLine(call, result)
            "lyricsRemoveLine" -> handleLyricsRemoveLine(call, result)
            "lyricsClear" -> handleLyricsClear(call, result)
            "lyricsSetFrame" -> handleLyricsSetFrame(call, result)
            "lyricsSetOverlayEnabled" -> handleLyricsSetOverlayEnabled(call, result)
            "coverWallSetParams" -> handleCoverWallSetParams(call, result)
            "coverWallUploadTexture" -> handleCoverWallUploadTexture(call, result)
            "coverWallClearTexture" -> handleCoverWallClearTexture(call, result)
            "getNativeHandle" -> handleGetNativeHandle(call, result)
            "dispose" -> handleDispose(call, result)
            else -> result.notImplemented()
        }
    }

    private fun handleCreate(call: MethodCall, result: MethodChannel.Result) {
        if (!nativeLoaded) {
            result.error(
                "NATIVE_LOAD_FAILED",
                nativeLoadError ?: "Failed to load librune_gl_texture_android.so",
                null,
            )
            return
        }

        val registry = textureRegistry
        val context = appContext
        if (registry == null || context == null) {
            result.error("DETACHED", "RuneGlTexturePlugin is not attached to an engine", null)
            return
        }

        val width = clampDimension(call.argument<Number>("width")?.toLong() ?: 2L)
        val height = clampDimension(call.argument<Number>("height")?.toLong() ?: 2L)
        val shaderDir = call.argument<String>("shaderDir") ?: ""
        val assetDir = call.argument<String>("assetDir") ?: ""
        val rawCacheDir = call.argument<String>("cacheDir")
        val cacheDir = if (!rawCacheDir.isNullOrEmpty()) {
            rawCacheDir
        } else {
            File(context.cacheDir, "rune_gl_program_cache").absolutePath
        }
        val sceneId = call.argument<String>("sceneId") ?: "growth"

        val producer = registry.createSurfaceProducer()
        producer.setSize(width, height)

        val initialSurface = producer.surface
        val handle = nativeCreate(
            initialSurface,
            width,
            height,
            shaderDir,
            assetDir,
            cacheDir,
            sceneId,
        )
        if (handle == 0L) {
            producer.release()
            result.error(
                "CREATE_FAILED",
                "Failed to initialize native Android EGL/GLES 3.0 renderer",
                null,
            )
            return
        }

        val textureId = producer.id()
        val entry = TextureEntry(
            producer = producer,
            nativeHandle = handle,
            width = width,
            height = height,
            surface = initialSurface,
        )
        entries[textureId] = entry

        producer.setCallback(
            object : TextureRegistry.SurfaceProducer.Callback {
                override fun onSurfaceAvailable() {
                    val active = entries[textureId] ?: return
                    active.producer.setSize(active.width, active.height)
                    val newSurface = active.producer.surface
                    active.surface = newSurface
                    active.surfaceAttached = true
                    nativeAttachSurface(
                        active.nativeHandle,
                        newSurface,
                        active.width,
                        active.height,
                    )
                    nativeRequestFrame(active.nativeHandle)
                }

                override fun onSurfaceCleanup() {
                    val active = entries[textureId] ?: return
                    active.surfaceAttached = false
                    active.surface = null
                    nativeDetachSurface(active.nativeHandle)
                }
            },
        )

        nativeRequestFrame(handle)
        result.success(textureId)
    }

    private fun handleResize(call: MethodCall, result: MethodChannel.Result) {
        val textureId = call.argument<Number>("textureId")?.toLong()
        val rawWidth = call.argument<Number>("width")?.toLong()
        val rawHeight = call.argument<Number>("height")?.toLong()
        if (textureId == null || rawWidth == null || rawHeight == null) {
            result.error("INVALID_ARGS", "resize requires textureId, width, height", null)
            return
        }

        val entry = entries[textureId]
        if (entry == null) {
            result.error("NOT_FOUND", "Unknown textureId", null)
            return
        }

        val width = clampDimension(rawWidth)
        val height = clampDimension(rawHeight)
        entry.producer.setSize(width, height)
        entry.width = width
        entry.height = height
        if (entry.surfaceAttached) {
            val updatedSurface = entry.producer.surface
            if (updatedSurface !== entry.surface) {
                entry.surface = updatedSurface
                nativeAttachSurface(entry.nativeHandle, updatedSurface, width, height)
            } else {
                nativeResize(entry.nativeHandle, width, height)
            }
        } else {
            nativeResize(entry.nativeHandle, width, height)
        }
        result.success(null)
    }

    private fun handleSetScene(call: MethodCall, result: MethodChannel.Result) {
        val textureId = call.argument<Number>("textureId")?.toLong()
        val sceneId = call.argument<String>("sceneId")
        if (textureId == null || sceneId.isNullOrEmpty()) {
            result.error("INVALID_ARGS", "setScene requires textureId and sceneId", null)
            return
        }

        val entry = entries[textureId]
        if (entry == null) {
            result.error("NOT_FOUND", "Unknown textureId", null)
            return
        }

        if (!nativeSetScene(entry.nativeHandle, sceneId)) {
            result.error("SET_SCENE_FAILED", "Failed to set scene '$sceneId'", null)
            return
        }
        result.success(null)
    }

    private fun handleMarkFrameAvailable(call: MethodCall, result: MethodChannel.Result) {
        val textureId = call.argument<Number>("textureId")?.toLong()
        if (textureId == null) {
            result.error("INVALID_ARGS", "markFrameAvailable requires textureId", null)
            return
        }

        val entry = entries[textureId]
        if (entry != null) {
            nativeRequestFrame(entry.nativeHandle)
        }
        result.success(null)
    }

    private fun handleGetCacheDir(result: MethodChannel.Result) {
        val context = appContext
        if (context == null) {
            result.success(null)
            return
        }
        result.success(File(context.cacheDir, "rune_gl_program_cache").absolutePath)
    }

    private fun decodeWarmupProgress(arr: DoubleArray): Map<String, Any> = mapOf(
        "active" to (arr[0] > 0.5),
        "completedSteps" to arr[1].toInt(),
        "totalSteps" to arr[2].toInt(),
        "progress" to arr[3],
        "etaSeconds" to arr[4],
        "currentSceneId" to arr[5].toInt(),
        "isComplete" to (arr[6] > 0.5),
    )

    private fun handleStartWarmup(call: MethodCall, result: MethodChannel.Result) {
        val textureId = call.argument<Number>("textureId")?.toLong()
        val tier = call.argument<Number>("tier")?.toInt() ?: 2
        if (textureId == null) {
            result.error("INVALID_ARGS", "startWarmup requires textureId", null)
            return
        }
        if (tier !in 0..3) {
            result.error("INVALID_ARGS", "startWarmup tier must be in 0..=3", null)
            return
        }
        val entry = entries[textureId]
        if (entry == null) {
            result.error("NOT_FOUND", "Unknown textureId", null)
            return
        }
        val progress = nativeStartWarmup(entry.nativeHandle, tier)
        if (progress == null || progress.size < 7) {
            result.error("WARMUP_FAILED", "Failed to start warmup", null)
            return
        }
        result.success(decodeWarmupProgress(progress))
    }

    private fun handleGetWarmupProgress(call: MethodCall, result: MethodChannel.Result) {
        val textureId = call.argument<Number>("textureId")?.toLong()
        if (textureId == null) {
            result.error("INVALID_ARGS", "getWarmupProgress requires textureId", null)
            return
        }
        val entry = entries[textureId]
        if (entry == null) {
            result.success(null)
            return
        }
        val progress = nativeGetWarmupProgress(entry.nativeHandle)
        if (progress == null || progress.size < 7) {
            result.success(null)
            return
        }
        result.success(decodeWarmupProgress(progress))
    }

    private fun handleLyricsUploadLine(call: MethodCall, result: MethodChannel.Result) {
        val textureId = call.argument<Number>("textureId")?.toLong()
        val lineId = call.argument<Number>("lineId")?.toInt()
        val width = call.argument<Number>("width")?.toInt()
        val height = call.argument<Number>("height")?.toInt()
        val rgba = call.argument<ByteArray>("rgba")
        if (textureId == null || lineId == null || width == null || height == null || rgba == null) {
            result.error("INVALID_ARGS", "lyricsUploadLine requires textureId, lineId, width, height, rgba", null)
            return
        }
        val entry = entries[textureId]
        if (entry == null) {
            result.success(false)
            return
        }
        result.success(nativeLyricsUploadLine(entry.nativeHandle, lineId, width, height, rgba))
    }

    private fun handleLyricsRemoveLine(call: MethodCall, result: MethodChannel.Result) {
        val textureId = call.argument<Number>("textureId")?.toLong()
        val lineId = call.argument<Number>("lineId")?.toInt()
        if (textureId == null || lineId == null) {
            result.error("INVALID_ARGS", "lyricsRemoveLine requires textureId and lineId", null)
            return
        }
        val entry = entries[textureId]
        if (entry == null) {
            result.success(false)
            return
        }
        result.success(nativeLyricsRemoveLine(entry.nativeHandle, lineId))
    }

    private fun handleLyricsClear(call: MethodCall, result: MethodChannel.Result) {
        val textureId = call.argument<Number>("textureId")?.toLong()
        if (textureId == null) {
            result.error("INVALID_ARGS", "lyricsClear requires textureId", null)
            return
        }
        val entry = entries[textureId]
        if (entry == null) {
            result.success(false)
            return
        }
        result.success(nativeLyricsClear(entry.nativeHandle))
    }

    private fun handleLyricsSetFrame(call: MethodCall, result: MethodChannel.Result) {
        val textureId = call.argument<Number>("textureId")?.toLong()
        val frame = call.argument<ByteArray>("frame")
        if (textureId == null || frame == null) {
            result.error("INVALID_ARGS", "lyricsSetFrame requires textureId and frame", null)
            return
        }
        val entry = entries[textureId]
        if (entry == null) {
            result.success(false)
            return
        }
        result.success(nativeLyricsSetFrame(entry.nativeHandle, frame))
    }

    private fun handleLyricsSetOverlayEnabled(call: MethodCall, result: MethodChannel.Result) {
        val textureId = call.argument<Number>("textureId")?.toLong()
        val enabled = call.argument<Boolean>("enabled")
        if (textureId == null || enabled == null) {
            result.error("INVALID_ARGS", "lyricsSetOverlayEnabled requires textureId and enabled", null)
            return
        }
        val entry = entries[textureId]
        if (entry == null) {
            result.success(false)
            return
        }
        result.success(nativeLyricsSetOverlayEnabled(entry.nativeHandle, enabled))
    }

    private fun handleCoverWallSetParams(call: MethodCall, result: MethodChannel.Result) {
        val textureId = call.argument<Number>("textureId")?.toLong()
        val floats = call.argument<FloatArray>("floats")
        val hasTimeOverride = call.argument<Boolean>("hasTimeOverride") ?: false
        val isDark = call.argument<Boolean>("isDark") ?: true
        if (textureId == null || floats == null || floats.size < 26) {
            result.error("INVALID_ARGS", "coverWallSetParams requires textureId and 26-float array", null)
            return
        }
        val entry = entries[textureId]
        if (entry == null) {
            result.success(false)
            return
        }
        result.success(nativeCoverWallSetParams(entry.nativeHandle, floats, hasTimeOverride, isDark))
    }

    private fun handleCoverWallUploadTexture(call: MethodCall, result: MethodChannel.Result) {
        val textureId = call.argument<Number>("textureId")?.toLong()
        val width = call.argument<Number>("width")?.toInt()
        val height = call.argument<Number>("height")?.toInt()
        val rgba = call.argument<ByteArray>("rgba")
        if (textureId == null || width == null || height == null || rgba == null) {
            result.error("INVALID_ARGS", "coverWallUploadTexture requires textureId, width, height, rgba", null)
            return
        }
        val entry = entries[textureId]
        if (entry == null) {
            result.success(false)
            return
        }
        result.success(nativeCoverWallUploadTexture(entry.nativeHandle, width, height, rgba))
    }

    private fun handleCoverWallClearTexture(call: MethodCall, result: MethodChannel.Result) {
        val textureId = call.argument<Number>("textureId")?.toLong()
        if (textureId == null) {
            result.error("INVALID_ARGS", "coverWallClearTexture requires textureId", null)
            return
        }
        val entry = entries[textureId]
        if (entry == null) {
            result.success(false)
            return
        }
        result.success(nativeCoverWallClearTexture(entry.nativeHandle))
    }

    private fun handleSetPaused(call: MethodCall, result: MethodChannel.Result) {
        val textureId = call.argument<Number>("textureId")?.toLong()
        val paused = call.argument<Boolean>("paused")
        if (textureId == null || paused == null) {
            result.error("INVALID_ARGS", "setPaused requires textureId and paused", null)
            return
        }
        val entry = entries[textureId]
        if (entry == null) {
            result.error("NOT_FOUND", "No texture found for id $textureId", null)
            return
        }
        nativeSetPaused(entry.nativeHandle, paused)
        result.success(null)
    }

    private fun handleGetNativeHandle(call: MethodCall, result: MethodChannel.Result) {
        val textureId = call.argument<Number>("textureId")?.toLong()
        if (textureId == null) {
            result.error("INVALID_ARGS", "getNativeHandle requires textureId", null)
            return
        }
        val entry = entries[textureId]
        result.success(entry?.nativeHandle)
    }

    private fun handleDispose(call: MethodCall, result: MethodChannel.Result) {
        val textureId = call.argument<Number>("textureId")?.toLong()
        if (textureId == null) {
            result.error("INVALID_ARGS", "dispose requires textureId", null)
            return
        }

        val entry = entries.remove(textureId)
        if (entry != null) {
            entry.producer.setCallback(null)
            entry.surface = null
            entry.surfaceAttached = false
            nativeDispose(entry.nativeHandle)
            entry.producer.release()
        }
        result.success(null)
    }

    private external fun nativeCreate(
        surface: Surface?,
        width: Int,
        height: Int,
        shaderDir: String,
        assetDir: String,
        cacheDir: String,
        sceneId: String,
    ): Long

    private external fun nativeAttachSurface(
        handle: Long,
        surface: Surface,
        width: Int,
        height: Int,
    )

    private external fun nativeDetachSurface(handle: Long)

    private external fun nativeResize(handle: Long, width: Int, height: Int)

    private external fun nativeSetScene(handle: Long, sceneId: String): Boolean

    private external fun nativeSetPaused(handle: Long, paused: Boolean)

    private external fun nativeRequestFrame(handle: Long)

    private external fun nativeStartWarmup(handle: Long, tier: Int): DoubleArray?

    private external fun nativeGetWarmupProgress(handle: Long): DoubleArray?

    private external fun nativeLyricsUploadLine(
        handle: Long,
        lineId: Int,
        width: Int,
        height: Int,
        rgba: ByteArray,
    ): Boolean

    private external fun nativeLyricsSetOverlayEnabled(
        handle: Long,
        enabled: Boolean,
    ): Boolean

    private external fun nativeCoverWallSetParams(
        handle: Long,
        floats: FloatArray,
        hasTimeOverride: Boolean,
        isDark: Boolean,
    ): Boolean

    private external fun nativeCoverWallUploadTexture(
        handle: Long,
        width: Int,
        height: Int,
        rgba: ByteArray,
    ): Boolean

    private external fun nativeCoverWallClearTexture(handle: Long): Boolean

    private external fun nativeLyricsRemoveLine(handle: Long, lineId: Int): Boolean

    private external fun nativeLyricsClear(handle: Long): Boolean

    private external fun nativeLyricsSetFrame(handle: Long, frame: ByteArray): Boolean

    private external fun nativeDispose(handle: Long)

    companion object {
        private const val CHANNEL_NAME = "rune_gl_texture"
        private const val TAG = "RuneGlTexturePlugin"

        @Volatile
        private var nativeLoaded = false

        @Volatile
        private var nativeLoadError: String? = null

        init {
            try {
                System.loadLibrary("rune_gl_texture_android")
                nativeLoaded = true
            } catch (err: UnsatisfiedLinkError) {
                nativeLoadError = err.message ?: err.toString()
                Log.e(TAG, "Failed to load rune_gl_texture_android", err)
            }
        }

        private fun clampDimension(value: Long): Int = value.coerceIn(2L, 8192L).toInt() and 1.inv()
    }
}
