package ci.not.rune

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.util.Log
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import java.util.concurrent.TimeUnit

/** Displays the current replica sync with an indeterminate progress bar. */
internal class PeerSyncNotification(
    private val context: Context,
    messenger: BinaryMessenger,
) {
    private val channel = MethodChannel(messenger, "ci.not.rune/peer_sync_notification")
    private val manager = context.getSystemService(NotificationManager::class.java)
    private val handler = Handler(Looper.getMainLooper())
    private var ongoing: Notification? = null
    private var lastChannelTitle: String? = null
    private val launchIntent: PendingIntent? by lazy {
        context.packageManager.getLaunchIntentForPackage(context.packageName)?.let {
            PendingIntent.getActivity(context, 2, it, PendingIntent.FLAG_IMMUTABLE)
        }
    }

    // Renew the same notification before it expires. The timeout still
    // clears it if the app process stops before Dart can send "hide".
    private val renew = object : Runnable {
        override fun run() {
            val notification = ongoing ?: return
            val delay = try {
                manager.notify(CHANNEL_ID, NOTIFICATION_ID, notification)
                RENEW_AFTER_MS
            } catch (error: RuntimeException) {
                Log.w("PeerSyncNotification", "Could not renew sync notification", error)
                RETRY_AFTER_MS
            }
            handler.postDelayed(this, delay)
        }
    }

    init {
        manager.cancel(CHANNEL_ID, NOTIFICATION_ID)
        channel.setMethodCallHandler { call, result ->
            when (call.method) {
                "show" -> result.success(show(call.arguments as String))
                "hide" -> {
                    hide()
                    result.success(null)
                }
                else -> result.notImplemented()
            }
        }
    }

    private fun show(title: String): Boolean {
        if (!manager.areNotificationsEnabled()) return false
        if (lastChannelTitle != title) {
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL_ID, title, NotificationManager.IMPORTANCE_LOW),
            )
            lastChannelTitle = title
        }
        if (manager.getNotificationChannel(CHANNEL_ID)?.importance == NotificationManager.IMPORTANCE_NONE) {
            return false
        }

        // Use one notification for all active passes.
        val builder = Notification.Builder(context, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_launcher_monochrome)
            .setContentTitle(title)
            .setCategory(Notification.CATEGORY_PROGRESS)
            .setProgress(0, 0, true)
            .setShowWhen(false)
            .setOnlyAlertOnce(true)
            .setOngoing(true)
            .setTimeoutAfter(EXPIRE_AFTER_MS)

        // The launch intent returns to Rune's existing task.
        launchIntent?.let { builder.setContentIntent(it) }
        val notification = builder.build()
        manager.notify(CHANNEL_ID, NOTIFICATION_ID, notification)
        ongoing = notification
        handler.removeCallbacks(renew)
        handler.postDelayed(renew, RENEW_AFTER_MS)
        return true
    }

    private fun hide() {
        ongoing = null
        handler.removeCallbacks(renew)
        manager.cancel(CHANNEL_ID, NOTIFICATION_ID)
    }

    fun detach() {
        channel.setMethodCallHandler(null)
        hide()
    }

    private companion object {
        const val CHANNEL_ID = "peer_library_sync"
        const val NOTIFICATION_ID = 1
        val EXPIRE_AFTER_MS = TimeUnit.MINUTES.toMillis(5)
        val RENEW_AFTER_MS = TimeUnit.MINUTES.toMillis(4)
        val RETRY_AFTER_MS = TimeUnit.SECONDS.toMillis(5)
    }
}
