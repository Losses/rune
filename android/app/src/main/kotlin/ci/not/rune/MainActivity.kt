package ci.not.rune

import android.content.Context
import android.content.Intent
import android.opengl.EGL14
import android.opengl.EGLConfig
import android.opengl.GLES20
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.android.TransparencyMode
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

class MainActivity: FlutterActivity() {
    private val mainHandler = Handler(Looper.getMainLooper())
    private var gpuInfoExecutor: ExecutorService? = null
    private var popChannel: MethodChannel? = null
    private var gpuInfoChannel: MethodChannel? = null
    private val gpuInfoLock = Any()
    private var gpuInfoQueried = false
    private var cachedRendererGpu: String? = null
    private var systemVolume: SystemVolume? = null
    private var syncForeground: SyncForeground? = null
    private var multicastLock: MulticastLock? = null
    private var documentTreeRecovery: DocumentTreeRecovery? = null
    private var mediaPermissions: MediaPermissions? = null
    private var peerSyncNotification: PeerSyncNotification? = null
    private var spectrumUnderlay: SpectrumUnderlayController? = null

    override fun getTransparencyMode(): TransparencyMode = TransparencyMode.transparent

    companion object {
        init {
            System.loadLibrary("hub")  // load Rust library
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        check(initializeContext(applicationContext)) { "Could not retain the Android application context" }
        super.onCreate(savedInstanceState)
        spectrumUnderlay?.ensureAttached()
    }

    private external fun initializeContext(context: Context): Boolean

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        documentTreeRecovery = DocumentTreeRecovery(this, flutterEngine.dartExecutor.binaryMessenger)
        mediaPermissions = MediaPermissions(this, flutterEngine.dartExecutor.binaryMessenger)
        peerSyncNotification = PeerSyncNotification(applicationContext, flutterEngine.dartExecutor.binaryMessenger)
        spectrumUnderlay = SpectrumUnderlayController(this, flutterEngine.dartExecutor.binaryMessenger)
        // Apple Music, in a build that includes it.
        appleMusicPlugin()?.let { flutterEngine.plugins.add(it) }
        popChannel = MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "ci.not.rune/pop")
        popChannel?.setMethodCallHandler { call, result ->
            if (call.method == "moveTaskToBack") {
                moveTaskToBack(true)
                result.success(null)
            } else {
                result.notImplemented()
            }
        }

        // The system volume, which Rune's volume control stands for while a platform host plays.
        systemVolume = SystemVolume(applicationContext).also {
            it.attach(flutterEngine.dartExecutor.binaryMessenger)
        }

        // The foreground service that keeps scans and replica sync running in the background.
        syncForeground = SyncForeground(applicationContext).also {
            it.attach(flutterEngine.dartExecutor.binaryMessenger)
        }

        // Wi-Fi multicast lock held only while LAN device discovery listens.
        multicastLock?.detach()
        multicastLock = MulticastLock(applicationContext).also {
            it.attach(flutterEngine.dartExecutor.binaryMessenger)
        }

        gpuInfoExecutor?.shutdownNow()
        val executor = Executors.newSingleThreadExecutor { runnable ->
            Thread(runnable, "rune-gpu-info").apply { isDaemon = true }
        }
        gpuInfoExecutor = executor

        gpuInfoChannel = MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "ci.not.rune/gpu_info")
        gpuInfoChannel?.setMethodCallHandler { call, result ->
            if (call.method == "getRendererGpu") {
                synchronized(gpuInfoLock) {
                    if (gpuInfoQueried) {
                        result.success(cachedRendererGpu)
                        return@setMethodCallHandler
                    }
                    if (executor.isShutdown) {
                        result.error("GPU_INFO_ERROR", "GPU info executor is shut down", null)
                        return@setMethodCallHandler
                    }
                }
                executor.execute {
                    try {
                        val renderer = queryRendererGpu()
                        synchronized(gpuInfoLock) {
                            cachedRendererGpu = renderer
                            gpuInfoQueried = true
                        }
                        mainHandler.post { result.success(renderer) }
                    } catch (e: Throwable) {
                        mainHandler.post {
                            result.error("GPU_INFO_ERROR", e.message, null)
                        }
                    } finally {
                        executor.shutdown()
                        synchronized(gpuInfoLock) {
                            if (gpuInfoExecutor === executor) {
                                gpuInfoExecutor = null
                            }
                        }
                    }
                }
            } else {
                result.notImplemented()
            }
        }
    }

    private fun queryRendererGpu(): String? {
        val display = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY)
        if (display == EGL14.EGL_NO_DISPLAY) return null

        val version = IntArray(2)
        if (!EGL14.eglInitialize(display, version, 0, version, 1)) return null

        val previousContext = EGL14.eglGetCurrentContext()
        val previousDraw = EGL14.eglGetCurrentSurface(EGL14.EGL_DRAW)
        val previousRead = EGL14.eglGetCurrentSurface(EGL14.EGL_READ)

        val configAttribs = intArrayOf(
            EGL14.EGL_RENDERABLE_TYPE, EGL14.EGL_OPENGL_ES2_BIT,
            EGL14.EGL_SURFACE_TYPE, EGL14.EGL_PBUFFER_BIT,
            EGL14.EGL_NONE
        )
        val configs = arrayOfNulls<EGLConfig>(1)
        val numConfigs = IntArray(1)
        if (!EGL14.eglChooseConfig(display, configAttribs, 0, configs, 0, 1, numConfigs, 0) ||
            numConfigs[0] <= 0 || configs[0] == null
        ) {
            return null
        }

        val surfaceAttribs = intArrayOf(
            EGL14.EGL_WIDTH, 1,
            EGL14.EGL_HEIGHT, 1,
            EGL14.EGL_NONE
        )
        var surface = EGL14.EGL_NO_SURFACE
        var context = EGL14.EGL_NO_CONTEXT
        var madeCurrent = false
        var renderer: String? = null
        try {
            surface = EGL14.eglCreatePbufferSurface(display, configs[0], surfaceAttribs, 0)
                ?: EGL14.EGL_NO_SURFACE
            if (surface == EGL14.EGL_NO_SURFACE) return null

            val contextAttribs = intArrayOf(
                EGL14.EGL_CONTEXT_CLIENT_VERSION, 2,
                EGL14.EGL_NONE
            )
            context = EGL14.eglCreateContext(display, configs[0], EGL14.EGL_NO_CONTEXT, contextAttribs, 0)
                ?: EGL14.EGL_NO_CONTEXT
            if (context == EGL14.EGL_NO_CONTEXT) return null

            madeCurrent = EGL14.eglMakeCurrent(display, surface, surface, context)
            if (madeCurrent) {
                renderer = GLES20.glGetString(GLES20.GL_RENDERER)
            }
        } finally {
            if (madeCurrent) {
                EGL14.eglMakeCurrent(display, previousDraw, previousRead, previousContext)
            }
            if (context != EGL14.EGL_NO_CONTEXT) {
                EGL14.eglDestroyContext(display, context)
            }
            if (surface != EGL14.EGL_NO_SURFACE) {
                EGL14.eglDestroySurface(display, surface)
            }
        }
        return renderer
    }

    override fun cleanUpFlutterEngine(flutterEngine: FlutterEngine) {
        popChannel?.setMethodCallHandler(null)
        popChannel = null
        gpuInfoChannel?.setMethodCallHandler(null)
        gpuInfoChannel = null
        gpuInfoExecutor?.shutdownNow()
        gpuInfoExecutor = null
        peerSyncNotification?.detach()
        peerSyncNotification = null
        spectrumUnderlay?.detach()
        spectrumUnderlay = null
        mediaPermissions?.detach()
        mediaPermissions = null
        documentTreeRecovery?.detach()
        documentTreeRecovery = null
        systemVolume?.detach()
        systemVolume = null
        syncForeground?.detach()
        syncForeground = null
        multicastLock?.detach()
        multicastLock = null
        mainHandler.removeCallbacksAndMessages(null)
        super.cleanUpFlutterEngine(flutterEngine)
    }

    override fun onDestroy() {
        multicastLock?.detach()
        multicastLock = null
        super.onDestroy()
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode == DocumentTreeRecovery.REQUEST_CODE) {
            documentTreeRecovery?.onResult(resultCode, data)
        } else {
            super.onActivityResult(requestCode, resultCode, data)
        }
    }

    /**
     * Though this method is marked as deprecated, it is still called by the system. And to avoid
     * Flutter killing entire app when back button is pressed, we override this method and handle
     * the back button press event here.
     */
    @Deprecated("Deprecated in newer Android versions for predictive back feature.")
    override fun onBackPressed() {
        val channel = popChannel
        if (channel == null) {
            super.onBackPressed()
            return
        }
        // Check if the Flutter side wants to handle the back button press event
        channel.invokeMethod("pop", null, object: MethodChannel.Result {
            override fun success(result: Any?) {
                if (result is Boolean) {
                    // true: Flutter side handled the back button press event, popping the route
                    // false: Flutter side did not handle, let's go to background
                    if (result) return else moveTaskToBack(true)
                } else {
                    super@MainActivity.onBackPressed()
                }
            }

            override fun error(errorCode: String, errorMessage: String?, errorDetails: Any?) {
                Log.e("Pop", "Error: $errorCode, $errorMessage, $errorDetails")
                super@MainActivity.onBackPressed()
            }

            override fun notImplemented() {
                Log.e("Pop", "Not implemented")
                super@MainActivity.onBackPressed()
            }
        })
    }
}
