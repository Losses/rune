package ci.not.rune

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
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

    init {
        channel.setMethodCallHandler { call, result ->
            when (call.method) {
                "show" -> {
                    show(call.arguments as String)
                    result.success(null)
                }
                "hide" -> {
                    manager.cancel(CHANNEL_ID, NOTIFICATION_ID)
                    result.success(null)
                }
                else -> result.notImplemented()
            }
        }
    }

    private fun show(title: String) {
        if (!manager.areNotificationsEnabled()) return
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL_ID, title, NotificationManager.IMPORTANCE_LOW),
        )

        // Use one notification for all active passes. Expire it if Rune is killed.
        val builder = Notification.Builder(context, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_launcher_monochrome)
            .setContentTitle(title)
            .setCategory(Notification.CATEGORY_PROGRESS)
            .setProgress(0, 0, true)
            .setShowWhen(false)
            .setOnlyAlertOnce(true)
            .setOngoing(true)
            .setTimeoutAfter(TimeUnit.MINUTES.toMillis(5))

        // The launch intent returns to Rune's existing task.
        context.packageManager.getLaunchIntentForPackage(context.packageName)?.let {
            builder.setContentIntent(PendingIntent.getActivity(context, 2, it, PendingIntent.FLAG_IMMUTABLE))
        }
        manager.notify(CHANNEL_ID, NOTIFICATION_ID, builder.build())
    }

    fun detach() {
        channel.setMethodCallHandler(null)
        manager.cancel(CHANNEL_ID, NOTIFICATION_ID)
    }

    private companion object {
        const val CHANNEL_ID = "peer_library_sync"
        const val NOTIFICATION_ID = 1
    }
}
