package ci.not.rune

import android.content.Context
import android.net.wifi.WifiManager
import android.util.Log
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel

/**
 * Holds a non-reference-counted [WifiManager.MulticastLock] while LAN device discovery listens
 * for multicast announcements on Wi-Fi.
 *
 * Dart calls `setActive` with a boolean. Both acquiring and releasing are idempotent, and
 * [detach] releases any held lock so it cannot leak battery when the engine tears down.
 */
class MulticastLock(private val context: Context) {
    companion object {
        private const val TAG = "MulticastLock"
        private const val LOCK_TAG = "rune-discovery"
    }

    private var channel: MethodChannel? = null
    private var lock: WifiManager.MulticastLock? = null

    /** Attaches the method channel to the engine's binary messenger. */
    fun attach(messenger: BinaryMessenger) {
        val channel = MethodChannel(messenger, "ci.not.rune/multicast_lock")
        channel.setMethodCallHandler { call, result ->
            when (call.method) {
                "setActive" -> {
                    val active = call.arguments as? Boolean
                    if (active == null) {
                        result.error("bad_arguments", "An active flag is needed.", null)
                    } else {
                        setActive(active, result)
                    }
                }
                else -> result.notImplemented()
            }
        }
        this.channel = channel
    }

    /** Releases the multicast lock if held and closes the channel. */
    fun detach() {
        release()
        lock = null
        channel?.setMethodCallHandler(null)
        channel = null
    }

    private fun setActive(active: Boolean, result: MethodChannel.Result) {
        val error = if (active) acquire() else release()
        if (error != null) {
            result.error(error.first, error.second, null)
        } else {
            result.success(null)
        }
    }

    private fun acquire(): Pair<String, String>? {
        return try {
            val current = lock ?: run {
                val wifi = context.applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
                if (wifi == null) {
                    val message = "WifiManager is unavailable; cannot acquire multicast lock"
                    Log.w(TAG, message)
                    return Pair("unavailable", message)
                }
                wifi.createMulticastLock(LOCK_TAG).apply {
                    setReferenceCounted(false)
                    lock = this
                }
            }
            if (!current.isHeld) {
                current.acquire()
            }
            null
        } catch (e: SecurityException) {
            val message = "Could not acquire multicast lock: ${e.message ?: e}"
            Log.w(TAG, message)
            Pair("security", message)
        } catch (e: RuntimeException) {
            val message = "Unexpected error acquiring multicast lock: ${e.message ?: e}"
            Log.w(TAG, message)
            Pair("multicast_lock_error", message)
        }
    }

    private fun release(): Pair<String, String>? {
        return try {
            val current = lock ?: return null
            if (current.isHeld) {
                current.release()
            }
            null
        } catch (e: SecurityException) {
            val message = "Could not release multicast lock: ${e.message ?: e}"
            Log.w(TAG, message)
            Pair("security", message)
        } catch (e: RuntimeException) {
            val message = "Unexpected error releasing multicast lock: ${e.message ?: e}"
            Log.w(TAG, message)
            Pair("multicast_lock_error", message)
        }
    }
}
