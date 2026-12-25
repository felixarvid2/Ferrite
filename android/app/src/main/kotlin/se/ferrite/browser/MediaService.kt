package se.ferrite.browser

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.util.Log
import androidx.core.content.ContextCompat

/**
 * Background play: a foreground service (type mediaPlayback) that keeps Ferrite running while a page
 * plays audio or video and the app is not visible, with a media notification and a media session
 * (lock screen, headset buttons, quick settings player). The page keeps playing in its WebView, which
 * BrowserActivity leaves running; the controls go to the page through [controls].
 *
 * Started by BrowserActivity when the app goes to the background during playback, stopped when the app
 * comes back, on Close, or after [IDLE_STOP_MS] paused.
 */
class MediaService : Service() {
    /** What the notification's buttons do: implemented by BrowserActivity. */
    interface Controls {
        fun mediaCommand(cmd: String, seekBy: Int = 0)

        /** Close in the notification: pause and stop background play. */
        fun mediaClosed()
    }

    private lateinit var session: MediaSession
    private var wakeLock: PowerManager.WakeLock? = null
    private val handler = Handler(Looper.getMainLooper())
    private var title = ""
    private var site = ""
    private var icon: Bitmap? = null
    private var playing = true
    private val idleStop = Runnable { closeFromUser() }

    override fun onCreate() {
        super.onCreate()
        instance = this
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL, getString(R.string.media_channel), NotificationManager.IMPORTANCE_LOW).apply {
                description = getString(R.string.media_channel_description)
                setShowBadge(false)
            },
        )
        session = MediaSession(this, "Ferrite").apply {
            setCallback(object : MediaSession.Callback() {
                override fun onPlay() { controls?.mediaCommand("play") }
                override fun onPause() { controls?.mediaCommand("pause") }
                override fun onStop() { closeFromUser() }
                override fun onFastForward() { controls?.mediaCommand("seek", SEEK) }
                override fun onRewind() { controls?.mediaCommand("seek", -SEEK) }
                override fun onSeekTo(pos: Long) = Unit
            })
            setSessionActivity(openApp())
            isActive = true
        }
        wakeLock = getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Ferrite:media")
            .apply { setReferenceCounted(false) }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_PLAY -> controls?.mediaCommand("play")
            ACTION_PAUSE -> controls?.mediaCommand("pause")
            ACTION_REWIND -> controls?.mediaCommand("seek", -SEEK)
            ACTION_FORWARD -> controls?.mediaCommand("seek", SEEK)
            ACTION_CLOSE -> {
                closeFromUser()
                return START_NOT_STICKY
            }
            else -> {
                title = intent?.getStringExtra(EXTRA_TITLE).orEmpty()
                site = intent?.getStringExtra(EXTRA_SITE).orEmpty()
                icon = pendingIcon
                pendingIcon = null
                playing = intent?.getBooleanExtra(EXTRA_PLAYING, true) ?: true
            }
        }
        // Every start must call startForeground, also for the button actions.
        publish()
        return START_NOT_STICKY
    }

    /** The page's state or title changed. */
    fun update(title: String, site: String, icon: Bitmap?, playing: Boolean) {
        this.title = title
        this.site = site
        this.icon = icon
        this.playing = playing
        publish()
    }

    private fun publish() {
        session.setMetadata(
            MediaMetadata.Builder()
                .putString(MediaMetadata.METADATA_KEY_TITLE, title.ifEmpty { site })
                .putString(MediaMetadata.METADATA_KEY_ARTIST, site)
                .apply { icon?.let { putBitmap(MediaMetadata.METADATA_KEY_DISPLAY_ICON, it) } }
                .build(),
        )
        session.setPlaybackState(
            PlaybackState.Builder()
                .setActions(
                    PlaybackState.ACTION_PLAY or PlaybackState.ACTION_PAUSE or PlaybackState.ACTION_PLAY_PAUSE or
                        PlaybackState.ACTION_STOP or PlaybackState.ACTION_REWIND or PlaybackState.ACTION_FAST_FORWARD,
                )
                .setState(
                    if (playing) PlaybackState.STATE_PLAYING else PlaybackState.STATE_PAUSED,
                    PlaybackState.PLAYBACK_POSITION_UNKNOWN,
                    if (playing) 1f else 0f,
                )
                .build(),
        )
        val n = notification()
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                startForeground(NOTIFICATION_ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
            } else {
                startForeground(NOTIFICATION_ID, n)
            }
        } catch (e: Exception) {
            // Android refused a foreground service (started too late from the background): playback
            // continues as long as Android keeps the app running.
            Log.w(TAG, "startForeground refused", e)
        }
        handler.removeCallbacks(idleStop)
        if (playing) {
            wakeLock?.acquire(WAKE_MAX_MS)
        } else {
            wakeLock?.takeIf { it.isHeld }?.release()
            handler.postDelayed(idleStop, IDLE_STOP_MS)
        }
    }

    private fun notification(): Notification {
        fun action(icon: Int, label: String, action: String) = Notification.Action.Builder(
            android.graphics.drawable.Icon.createWithResource(this, icon),
            label,
            PendingIntent.getService(this, action.hashCode(), Intent(this, MediaService::class.java).setAction(action), PendingIntent.FLAG_IMMUTABLE),
        ).build()
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_media_notification)
            .setContentTitle(title.ifEmpty { site })
            .setContentText(site)
            .setLargeIcon(icon)
            .setContentIntent(openApp())
            .setDeleteIntent(
                PendingIntent.getService(this, 99, Intent(this, MediaService::class.java).setAction(ACTION_CLOSE), PendingIntent.FLAG_IMMUTABLE),
            )
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setOngoing(playing)
            .setShowWhen(false)
            .setCategory(Notification.CATEGORY_TRANSPORT)
            .addAction(action(android.R.drawable.ic_media_rew, resources.getQuantityString(R.plurals.media_back, SEEK, SEEK), ACTION_REWIND))
            .addAction(
                if (playing) action(android.R.drawable.ic_media_pause, getString(R.string.media_pause), ACTION_PAUSE)
                else action(android.R.drawable.ic_media_play, getString(R.string.media_play), ACTION_PLAY),
            )
            .addAction(action(android.R.drawable.ic_media_ff, resources.getQuantityString(R.plurals.media_forward, SEEK, SEEK), ACTION_FORWARD))
            .addAction(action(android.R.drawable.ic_menu_close_clear_cancel, getString(R.string.close), ACTION_CLOSE))
            .setStyle(Notification.MediaStyle().setMediaSession(session.sessionToken).setShowActionsInCompactView(0, 1, 2))
            .build()
    }

    private fun openApp(): PendingIntent = PendingIntent.getActivity(
        this,
        0,
        Intent(this, BrowserActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    private fun closeFromUser() {
        controls?.mediaClosed()
        stopSelf()
    }

    override fun onDestroy() {
        handler.removeCallbacks(idleStop)
        wakeLock?.takeIf { it.isHeld }?.release()
        session.isActive = false
        session.release()
        stopForeground(STOP_FOREGROUND_REMOVE)
        if (instance === this) instance = null
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    companion object {
        private const val TAG = "MediaService"
        private const val CHANNEL = "media"
        private const val NOTIFICATION_ID = 7
        private const val SEEK = 10
        private const val IDLE_STOP_MS = 10 * 60_000L
        private const val WAKE_MAX_MS = 4 * 60 * 60_000L
        private const val ACTION_PLAY = "se.ferrite.browser.media.PLAY"
        private const val ACTION_PAUSE = "se.ferrite.browser.media.PAUSE"
        private const val ACTION_REWIND = "se.ferrite.browser.media.REWIND"
        private const val ACTION_FORWARD = "se.ferrite.browser.media.FORWARD"
        private const val ACTION_CLOSE = "se.ferrite.browser.media.CLOSE"
        private const val EXTRA_TITLE = "title"
        private const val EXTRA_SITE = "site"
        private const val EXTRA_PLAYING = "playing"

        /** Set by BrowserActivity while it exists. */
        var controls: Controls? = null

        /** The running service, if any (same process). */
        var instance: MediaService? = null
            private set

        // Bitmaps do not go through the intent (size limits); handed over in-process.
        private var pendingIcon: Bitmap? = null

        val running: Boolean get() = instance != null

        fun start(ctx: Context, title: String, site: String, icon: Bitmap?, playing: Boolean) {
            instance?.let {
                it.update(title, site, icon, playing)
                return
            }
            pendingIcon = icon
            val i = Intent(ctx, MediaService::class.java)
                .putExtra(EXTRA_TITLE, title)
                .putExtra(EXTRA_SITE, site)
                .putExtra(EXTRA_PLAYING, playing)
            try {
                ContextCompat.startForegroundService(ctx, i)
            } catch (e: Exception) {
                // Not allowed from the background on this Android version: no notification, but the
                // page keeps playing while Android keeps Ferrite running.
                Log.w(TAG, "could not start background play", e)
                pendingIcon = null
            }
        }

        fun stop(ctx: Context) {
            if (instance == null) return
            ctx.stopService(Intent(ctx, MediaService::class.java))
        }
    }
}
