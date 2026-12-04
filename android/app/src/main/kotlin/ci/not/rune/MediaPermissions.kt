package ci.not.rune

import android.app.Activity
import android.os.Build
import com.hjq.permissions.OnPermissionCallback
import com.hjq.permissions.XXPermissions
import com.hjq.permissions.permission.PermissionLists
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel

/** Bridges Rune's library permissions to XXPermissions. */
internal class MediaPermissions(private val activity: Activity, messenger: BinaryMessenger) {
    private val channel = MethodChannel(messenger, "ci.not.rune/media_permissions")
    private var pending: MethodChannel.Result? = null

    init {
        channel.setMethodCallHandler { call, result ->
            when (call.method) {
                "sdkInt" -> result.success(Build.VERSION.SDK_INT)
                "isGranted", "request", "openSettings" -> handlePermission(call, result)
                else -> result.notImplemented()
            }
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

        // Return the current state without launching a screen when possible.
        val granted = XXPermissions.isGrantedPermission(activity, permission)
        if (call.method == "isGranted" || granted || activity.isFinishing || activity.isDestroyed) {
            result.success(granted)
            return
        }
        if (pending != null) {
            result.error("PERMISSION_BUSY", "A permission request is already open", null)
            return
        }

        // Complete the method after the OS prompt or settings page returns.
        val callback = OnPermissionCallback { _, denied ->
            if (pending === result) {
                pending = null
                result.success(denied.isEmpty())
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
            }
        }
    }

    fun detach() {
        pending?.success(false)
        pending = null
        channel.setMethodCallHandler(null)
    }
}
