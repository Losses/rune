package ci.not.rune

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import io.flutter.plugin.common.MethodChannel

/**
 * Keeps the process running while a library scan or a replica metadata sync runs and Rune is
 * not in the foreground: without a foreground service Android freezes the cached process, and
 * the hub's workers stop with it.
 *
 * Dart decides all of it through [SyncForeground]: [setActive] starts the service in the
 * foreground while initialization work runs and stops it once none does. A partial wake lock,
 * held only while the service runs and bounded by a rolling [WAKE_LOCK_LEASE_MS] lease, keeps
 * Doze from suspending the CPU under it. The service stops when the app's task is removed, and
 * when Android 15's dataSync time limit ends it.
 */
class SyncService : Service() {
    companion object {
        private const val TAG = "SyncService"

        private const val CHANNEL_ID = "sync"

        // 1 is PlaybackService's notification.
        private const val NOTIFICATION_ID = 2

        /** Rolling wake-lock lease renewed on active sync commands or progress signals. */
        private const val WAKE_LOCK_LEASE_MS = 15 * 60 * 1000L

        private val main = Handler(Looper.getMainLooper())

        // Only the main thread touches these: whether work runs, the service from its first
        // start until it is released, when the app's task was last removed, and the channel
        // that tells Dart about a refusal or a timeout.
        private var wanted = false
        private var running: SyncService? = null
        private var taskRemovedAt = Long.MIN_VALUE
        private var reporting: MethodChannel? = null

        /** Starts the service while initialization work runs, and stops it once none does. */
        @JvmStatic
        fun setActive(context: Context, active: Boolean) {
            val at = SystemClock.elapsedRealtime()
            main.post {
                wanted = active
                val service = running
                if (active) {
                    if (service == null) {
                        if (at > taskRemovedAt) {
                            // A call made before the app's task was removed is of the work that
                            // ended with it, and starts nothing.
                            start(context.applicationContext)
                        }
                    } else {
                        service.renewWakeLock()
                    }
                } else {
                    service?.release()
                }
            }
        }

        /** The channel that hears about a refusal or a timeout, or none once Dart detaches. */
        @JvmStatic
        fun reportTo(channel: MethodChannel?) {
            main.post { reporting = channel }
        }

        private fun start(context: Context) {
            val intent = Intent(context, SyncService::class.java)
            try {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    context.startForegroundService(intent)
                } else {
                    context.startService(intent)
                }
            } catch (e: IllegalStateException) {
                // Android 12 and later refuse a foreground service that starts in the
                // background without an exemption.
                Log.w(TAG, "Could not start the sync service: $e")
                report("refused")
            }
        }

        private fun report(reason: String) {
            reporting?.invokeMethod("interrupted", reason)
        }
    }

    private lateinit var notifications: NotificationManager
    private var wakeLock: PowerManager.WakeLock? = null
    private var released = false

    override fun onCreate() {
        super.onCreate()
        notifications = getSystemService(NotificationManager::class.java)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                getString(R.string.sync_channel),
                NotificationManager.IMPORTANCE_LOW,
            )
            channel.setShowBadge(false)
            notifications.createNotificationChannel(channel)
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (!wanted) {
            // The work ended between the start and here.
            release()
            return START_NOT_STICKY
        }
        // A new start can reach this instance before the previous stop destroyed it, so
        // the released flag belongs to one start cycle rather than to the instance.
        released = false
        running = this
        enterForeground()
        return START_NOT_STICKY
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onTaskRemoved(rootIntent: Intent?) {
        // The work ends with the app's task.
        taskRemovedAt = SystemClock.elapsedRealtime()
        release()
        super.onTaskRemoved(rootIntent)
    }

    // Android 15 (API 35) ends a dataSync service at its 6-hour day limit and crashes the app
    // unless the service stops itself within seconds of this call.
    override fun onTimeout(startId: Int, fgsType: Int) {
        report("timeout")
        release()
    }

    override fun onDestroy() {
        release()
        super.onDestroy()
    }

    private fun enterForeground() {
        val notification = notification()
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                startForeground(
                    NOTIFICATION_ID,
                    notification,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
                )
            } else {
                startForeground(NOTIFICATION_ID, notification)
            }
            renewWakeLock()
        } catch (e: IllegalStateException) {
            // Refused in the background without an exemption: the service must stop at once,
            // as `startForegroundService` asks for the foreground it did not get.
            Log.w(TAG, "Could not run the sync service in the foreground: $e")
            report("refused")
            release()
        }
    }

    private fun renewWakeLock() {
        if (released) return
        val lock = wakeLock ?: run {
            val power = getSystemService(Context.POWER_SERVICE) as PowerManager
            power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "rune:sync").apply {
                setReferenceCounted(false)
            }.also { wakeLock = it }
        }
        lock.acquire(WAKE_LOCK_LEASE_MS)
    }

    /** Stops the service and gives up everything it holds. Once released, it runs no more. */
    private fun release() {
        if (released) return
        released = true
        if (running === this) running = null
        wakeLock?.let { if (it.isHeld) it.release() }
        wakeLock = null
        stopForeground(STOP_FOREGROUND_REMOVE)
        notifications.cancel(NOTIFICATION_ID)
        stopSelf()
    }

    private fun notification(): Notification {
        val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(this, CHANNEL_ID)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(this)
        }
        return builder
            .setSmallIcon(R.drawable.ic_launcher_monochrome)
            .setContentTitle(getString(R.string.sync_title))
            .setContentText(getString(R.string.sync_text))
            .setContentIntent(openApp())
            .setOnlyAlertOnce(true)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setCategory(Notification.CATEGORY_PROGRESS)
            .setShowWhen(false)
            .setOngoing(true)
            .build()
    }

    private fun openApp(): PendingIntent {
        val intent = Intent(this, MainActivity::class.java)
            .setAction(Intent.ACTION_MAIN)
            .addCategory(Intent.CATEGORY_LAUNCHER)
        return PendingIntent.getActivity(this, 0, intent, PendingIntent.FLAG_IMMUTABLE)
    }
}