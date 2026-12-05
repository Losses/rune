package ci.not.rune

import android.app.Activity
import android.os.Build
import android.os.Handler
import android.os.Looper
import com.hjq.permissions.OnPermissionCallback
import com.hjq.permissions.XXPermissions
import com.hjq.permissions.permission.PermissionLists
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel

/** Bridges Rune's library permissions to XXPermissions. */
internal class MediaPermissions(private val activity: Activity, messenger: BinaryMessenger) {
    private val channel = MethodChannel(messenger, "ci.not.rune/media_permissions")
    private val handler = Handler(Looper.getMainLooper())
    private val requests = ArrayDeque<Pair<MethodCall, MethodChannel.Result>>()
    private val resumeRequests = Runnable { startNextRequest() }
    private var pending: MethodChannel.Result? = null

    // Status queries can run immediately. Only one system prompt or settings
    // screen can be open, so wait for an earlier request before launching one.
    init {
        channel.setMethodCallHandler { call, result ->
            when (call.method) {
                "sdkInt" -> result.success(Build.VERSION.SDK_INT)
                "isGranted" -> handlePermission(call, result)
                "request", "openSettings" -> {
                    requests.addLast(call to result)
                    startNextRequest()
                }
                else -> result.notImplemented()
            }
        }
    }

    private fun startNextRequest() {
        while (pending == null && requests.isNotEmpty()) {
            val (call, result) = requests.removeFirst()
            handlePermission(call, result)
        }
    }

    private fun handlePermission(call: MethodCall, result: MethodChannel.Result) {
        // XXPermissions maps media read to legacy storage on Android 12L and below.
        val permission = when (call.arguments) {
            "audio" -> PermissionLists.getReadMediaAudioPermission()
            "allFiles" -> PermissionLists.getManageExternalStoragePermission()
            "notification" -> PermissionLists.getPostNotificationsPermission()
            else -> {
                result.error("UNKNOWN_PERMISSION", "Unknown library permission", null)
                return
            }
        }

        // Answer status queries without opening a screen. Handle failures
        // here because queued requests may be resumed outside the channel.
        val granted = try {
            XXPermissions.isGrantedPermission(activity, permission)
        } catch (error: Exception) {
            result.error("PERMISSION_REQUEST", error.message, null)
            return
        }
        if (call.method == "isGranted" || granted || activity.isFinishing || activity.isDestroyed) {
            result.success(granted)
            return
        }
        // Start the next request after XXPermissions has finished its callback.
        val callback = OnPermissionCallback { _, denied ->
            if (pending === result) {
                pending = null
                result.success(denied.isEmpty())
                handler.post(resumeRequests)
            }
        }
        pending = result

        // All-files access uses its settings page on Android 11+. The generic
        // request API also validates legacy write access, which Rune never requests.
        try {
            if (call.method == "openSettings" || call.arguments == "allFiles") {
                XXPermissions.startPermissionActivity(activity, permission, callback)
            } else {
                XXPermissions.with(activity).permission(permission).request(callback)
            }
        } catch (error: Exception) {
            if (pending === result) {
                pending = null
                result.error("PERMISSION_REQUEST", error.message, null)
                handler.post(resumeRequests)
            }
        }
    }

    fun detach() {
        channel.setMethodCallHandler(null)
        handler.removeCallbacks(resumeRequests)
        pending?.success(false)
        pending = null
        requests.forEach { (_, result) -> result.success(false) }
        requests.clear()
    }
}
