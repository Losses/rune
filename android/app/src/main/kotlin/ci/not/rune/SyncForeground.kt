package ci.not.rune

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.PowerManager
import android.provider.Settings
import android.util.Log
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel

/**
 * Dart's hold on [SyncService], which keeps library scans and replica metadata sync running
 * while Rune is not in the foreground.
 *
 * Dart calls `setActive` with whether initialization work runs, reads whether the user already
 * exempts Rune from battery optimizations with `isIgnoringBatteryOptimizations`, and opens the
 * system's exemption screen with `requestIgnoreBatteryOptimizations`. The exemption both lets
 * the service start from the background on Android 12 and later and keeps Doze from stalling
 * the work. The service reports `interrupted` with `refused` or `timeout` when Android would
 * not let it run in the foreground or ended it at the dataSync time limit.
 */
class SyncForeground(private val context: Context) {
    companion object {
        private const val TAG = "SyncForeground"
    }

    private var channel: MethodChannel? = null

    /** Creates the channel on the engine's messenger and lets the service report through it. */
    fun attach(messenger: BinaryMessenger) {
        val channel = MethodChannel(messenger, "ci.not.rune/sync_foreground")
        channel.setMethodCallHandler { call, result ->
            when (call.method) {
                "setActive" -> {
                    val active = call.arguments as? Boolean
                    if (active == null) {
                        result.error("bad_arguments", "An active flag is needed.", null)
                    } else {
                        SyncService.setActive(context, active)
                        result.success(null)
                    }
                }
                "isIgnoringBatteryOptimizations" -> result.success(ignoringBatteryOptimizations())
                "requestIgnoreBatteryOptimizations" -> {
                    requestIgnoreBatteryOptimizations()
                    result.success(null)
                }
                else -> result.notImplemented()
            }
        }
        this.channel = channel
        SyncService.reportTo(channel)
    }

    /** Closes the channel and stops the service, which has no driver left once Dart detaches. */
    fun detach() {
        SyncService.reportTo(null)
        SyncService.setActive(context, false)
        channel?.setMethodCallHandler(null)
        channel = null
    }

    private fun power() = context.getSystemService(Context.POWER_SERVICE) as PowerManager

    private fun ignoringBatteryOptimizations() =
        power().isIgnoringBatteryOptimizations(context.packageName)

    private fun requestIgnoreBatteryOptimizations() {
        if (ignoringBatteryOptimizations()) return
        val intent = Intent(
            Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
            Uri.parse("package:" + context.packageName),
        ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        try {
            context.startActivity(intent)
        } catch (e: ActivityNotFoundException) {
            // Some devices ship without the exemption screen.
            Log.w(TAG, "Could not open the battery optimization screen: $e")
        }
    }
}