package ci.not.rune

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.opengl.EGL14
import android.opengl.EGLConfig
import android.opengl.GLES20
import android.os.Build
import android.os.Bundle
import android.provider.OpenableColumns
import android.util.Log
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.io.File
import java.util.UUID
import kotlin.concurrent.thread

class MainActivity: FlutterActivity() {
    private var popChannel: MethodChannel? = null
    private var sceneChannel: MethodChannel? = null
    private var gpuInfoChannel: MethodChannel? = null
    private var systemVolume: SystemVolume? = null
    private var documentTreeRecovery: DocumentTreeRecovery? = null

    // Scene file paths received before Dart called takePending.
    private val pendingSceneFiles = mutableListOf<String>()
    private var dartListening = false

    companion object {
        init {
            System.loadLibrary("hub")  // load Rust library
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        check(initializeContext(applicationContext)) { "Could not retain the Android application context" }
        super.onCreate(savedInstanceState)
    }

    private external fun initializeContext(context: Context): Boolean

    /** Hands the engine's texture registry to the hub, which shows the visualizer in a texture. */
    private external fun attachFlutter(registry: Any): Boolean

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        documentTreeRecovery = DocumentTreeRecovery(this, flutterEngine.dartExecutor.binaryMessenger)
        // Apple Music, in a build that includes it.
        appleMusicPlugin()?.let { flutterEngine.plugins.add(it) }
        if (!attachFlutter(flutterEngine.renderer)) {
            Log.e("Visualizer", "The hub could not take the texture registry")
        }
        popChannel = MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "ci.not.rune/pop")

        // The system volume, which Rune's volume control stands for while a platform host plays.
        systemVolume = SystemVolume(applicationContext).also {
            it.attach(flutterEngine.dartExecutor.binaryMessenger)
        }

        // Scene files: paths queue until Dart has called takePending once, then they are sent
        // with "open".
        sceneChannel = MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "ci.not.rune/scene_files")
        sceneChannel?.setMethodCallHandler { call, result ->
            when (call.method) {
                "takePending" -> {
                    val paths = ArrayList(pendingSceneFiles)
                    pendingSceneFiles.clear()
                    dartListening = true
                    result.success(paths)
                }
                // Dart deletes a copy once it is imported, and only inside this folder.
                "copiesDir" -> result.success(sceneCopiesDir().absolutePath)
                else -> result.notImplemented()
            }
        }
        // The file that launched the app.
        handleSceneIntent(intent)

        gpuInfoChannel = MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "ci.not.rune/gpu_info")
        gpuInfoChannel?.setMethodCallHandler { call, result ->
            if (call.method == "getRendererGpu") {
                result.success(queryRendererGpu())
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
        val surface = EGL14.eglCreatePbufferSurface(display, configs[0], surfaceAttribs, 0)
        if (surface == null || surface == EGL14.EGL_NO_SURFACE) return null

        val contextAttribs = intArrayOf(
            EGL14.EGL_CONTEXT_CLIENT_VERSION, 2,
            EGL14.EGL_NONE
        )
        val context = EGL14.eglCreateContext(display, configs[0], EGL14.EGL_NO_CONTEXT, contextAttribs, 0)
        if (context == null || context == EGL14.EGL_NO_CONTEXT) {
            EGL14.eglDestroySurface(display, surface)
            return null
        }

        var renderer: String? = null
        try {
            if (EGL14.eglMakeCurrent(display, surface, surface, context)) {
                renderer = GLES20.glGetString(GLES20.GL_RENDERER)
            }
        } finally {
            EGL14.eglMakeCurrent(display, previousDraw, previousRead, previousContext)
            EGL14.eglDestroyContext(display, context)
            EGL14.eglDestroySurface(display, surface)
        }
        return renderer
    }

    override fun cleanUpFlutterEngine(flutterEngine: FlutterEngine) {
        documentTreeRecovery?.detach()
        documentTreeRecovery = null
        systemVolume?.detach()
        systemVolume = null
        super.cleanUpFlutterEngine(flutterEngine)
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode == DocumentTreeRecovery.REQUEST_CODE) {
            documentTreeRecovery?.onResult(resultCode, data)
        } else {
            super.onActivityResult(requestCode, resultCode, data)
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleSceneIntent(intent)
    }

    /**
     * Copies the file a VIEW or SEND intent points at into the cache and passes its path to Dart.
     * The content is not checked here: the MIME types of the intent filters are broad and content
     * URIs often have no extension, so the importer validates the archive.
     */
    private fun handleSceneIntent(intent: Intent?) {
        if (intent == null || intent.getBooleanExtra("sceneHandled", false)) return
        if (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return
        val uri: Uri? = when (intent.action) {
            Intent.ACTION_VIEW -> intent.data
            Intent.ACTION_SEND ->
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableExtra(Intent.EXTRA_STREAM)
                }
            else -> null
        }
        if (uri == null) return
        // The same intent is handed back when the activity is recreated, import it only once.
        intent.putExtra("sceneHandled", true)

        thread {
            val path = copyToCache(uri)
            if (path != null) {
                runOnUiThread { deliverSceneFile(path) }
            }
        }
    }

    private fun deliverSceneFile(path: String) {
        val channel = sceneChannel
        if (dartListening && channel != null) {
            channel.invokeMethod("open", listOf(path))
        } else {
            pendingSceneFiles.add(path)
        }
    }

    /** The folder scene files are copied into, each copy in a folder of its own. */
    private fun sceneCopiesDir() = File(cacheDir, "scene-imports")

    private fun copyToCache(uri: Uri): String? {
        return try {
            var name: String? = null
            if (uri.scheme == "content") {
                contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
                    if (it.moveToFirst()) name = it.getString(0)
                }
            } else {
                name = uri.lastPathSegment
            }
            // Only the last path component, so that a name can not escape the folder.
            val fileName = File(name ?: "").name.ifEmpty { "scene.runescene" }
            // Each copy gets its own folder, so a file of the same name that is still
            // importing is not overwritten.
            val folder = File(sceneCopiesDir(), UUID.randomUUID().toString())
            folder.mkdirs()
            val target = File(folder, fileName)
            val input = contentResolver.openInputStream(uri) ?: return null
            input.use { source -> target.outputStream().use { source.copyTo(it) } }
            target.absolutePath
        } catch (e: Exception) {
            Log.e("SceneFiles", "Could not copy the scene file: $e")
            null
        }
    }

    /**
     * Though this method is marked as deprecated, it is still called by the system. And to avoid
     * Flutter killing entire app when back button is pressed, we override this method and handle
     * the back button press event here.
     */
    @Deprecated("Deprecated in newer Android versions for predictive back feature.")
    override fun onBackPressed() {
        // Check if the Flutter side wants to handle the back button press event
        popChannel?.invokeMethod("pop", null, object: MethodChannel.Result {
            override fun success(result: Any?) {
                if (result is Boolean) {
                    // true: Flutter side handled the back button press event, popping the route
                    // false: Flutter side did not handle, let's go to background
                    if (result) return else moveTaskToBack(true)
                }
            }

            override fun error(errorCode: String, errorMessage: String?, errorDetails: Any?) {
                Log.e("Pop", "Error: $errorCode, $errorMessage, $errorDetails")
            }

            override fun notImplemented() {
                Log.e("Pop", "Not implemented")
            }
        })
    }
}
