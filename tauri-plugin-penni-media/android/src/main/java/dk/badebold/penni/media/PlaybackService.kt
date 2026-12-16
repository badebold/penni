package dk.badebold.penni.media

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.util.Log
import android.support.v4.media.MediaMetadataCompat
import android.support.v4.media.session.MediaSessionCompat
import android.support.v4.media.session.PlaybackStateCompat
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import java.net.URL
import java.util.concurrent.Executors

private data class NowPlaying(
    val playing: Boolean,
    val title: String,
    val artist: String,
    val album: String,
    val cover: Bitmap?,
    val position: Double,
    val duration: Double,
)

class PlaybackService : Service() {

    companion object {
        const val ACTION_UPDATE = "dk.badebold.penni.media.UPDATE"
        const val ACTION_PLAY = "dk.badebold.penni.media.PLAY"
        const val ACTION_PAUSE = "dk.badebold.penni.media.PAUSE"
        const val ACTION_NEXT = "dk.badebold.penni.media.NEXT"
        const val ACTION_PREVIOUS = "dk.badebold.penni.media.PREVIOUS"

        private const val CHANNEL_ID = "penni_playback"
        private const val NOTIFICATION_ID = 1
        private const val COVER_MAX_DIMENSION = 256
        private const val COVER_FETCH_TIMEOUT_MS = 5000
        private const val TAG = "PenniMedia"

        var controlListener: ((String) -> Unit)? = null
    }

    private lateinit var mediaSession: MediaSessionCompat
    private val executor = Executors.newSingleThreadExecutor()
    private var isForeground = false
    private lateinit var playbackWakeLock: PowerManager.WakeLock
    private var cachedCoverUrl: String? = null
    private var cachedCover: Bitmap? = null

    override fun onCreate() {
        super.onCreate()
        Log.i(TAG, "Playback service created")
        playbackWakeLock = (getSystemService(POWER_SERVICE) as PowerManager).newWakeLock(
            PowerManager.PARTIAL_WAKE_LOCK,
            "$packageName:PenniPlayback",
        ).apply { setReferenceCounted(false) }
        mediaSession = MediaSessionCompat(this, "penni").apply {
            setFlags(
                MediaSessionCompat.FLAG_HANDLES_MEDIA_BUTTONS or
                    MediaSessionCompat.FLAG_HANDLES_TRANSPORT_CONTROLS,
            )
            setCallback(object : MediaSessionCompat.Callback() {
                override fun onPlay() {
                    controlListener?.invoke("play")
                }

                override fun onPause() {
                    controlListener?.invoke("pause")
                }

                override fun onSkipToNext() {
                    controlListener?.invoke("next")
                }

                override fun onSkipToPrevious() {
                    controlListener?.invoke("previous")
                }
            })
            isActive = true
        }
        createChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        Log.i(TAG, "Playback service command: ${intent?.action}")
        when (intent?.action) {
            ACTION_UPDATE -> handleUpdate(intent)
            ACTION_PLAY -> controlListener?.invoke("play")
            ACTION_PAUSE -> controlListener?.invoke("pause")
            ACTION_NEXT -> controlListener?.invoke("next")
            ACTION_PREVIOUS -> controlListener?.invoke("previous")
        }
        return START_STICKY
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        releasePlaybackWakeLock()
        executor.execute {
            NotificationManagerCompat.from(this).cancel(NOTIFICATION_ID)
            mediaSession.release()
        }
        executor.shutdown()
        super.onDestroy()
    }

    private fun createChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val manager = getSystemService(NotificationManager::class.java)
            val channel = NotificationChannel(
                CHANNEL_ID,
                "Playback",
                NotificationManager.IMPORTANCE_LOW,
            )
            manager.createNotificationChannel(channel)
        }
    }

    private fun handleUpdate(intent: Intent) {
        val playing = intent.getBooleanExtra("playing", false)
        val title = intent.getStringExtra("title") ?: ""
        val artist = intent.getStringExtra("artist") ?: ""
        val album = intent.getStringExtra("album") ?: ""
        val coverUrl = intent.getStringExtra("coverUrl")
        val position = intent.getDoubleExtra("position", 0.0)
        val duration = intent.getDoubleExtra("duration", 0.0)

        // A mediaPlayback foreground service keeps Android from killing the
        // process, but does not keep the CPU awake. Web Audio/WebCodecs runs in
        // the WebView, so hold a partial lock for the duration of playback to
        // prevent the audio worklet from stalling after the device sleeps.
        if (playing) {
            if (!playbackWakeLock.isHeld) playbackWakeLock.acquire()
            // startForegroundService() has a short deadline. Promote the
            // service immediately, before any network-backed cover loading.
            startForeground(NOTIFICATION_ID, buildNotification(
                NowPlaying(playing, title, artist, album, null, position, duration),
            ))
            isForeground = true
        } else {
            releasePlaybackWakeLock()
        }

        executor.execute {
            val nowPlaying = NowPlaying(
                playing, title, artist, album, loadBitmapCached(coverUrl), position, duration,
            )
            updateSession(nowPlaying)

            val notification = buildNotification(nowPlaying)
            if (playing) {
                NotificationManagerCompat.from(this@PlaybackService)
                    .notify(NOTIFICATION_ID, notification)
            } else {
                if (isForeground) {
                    stopForeground(STOP_FOREGROUND_DETACH)
                    isForeground = false
                }
                val notifications = NotificationManagerCompat.from(this@PlaybackService)
                if (notifications.areNotificationsEnabled()) {
                    notifications.notify(NOTIFICATION_ID, notification)
                }
            }
        }
    }

    private fun releasePlaybackWakeLock() {
        if (::playbackWakeLock.isInitialized && playbackWakeLock.isHeld) {
            playbackWakeLock.release()
        }
    }

    private fun updateSession(nowPlaying: NowPlaying) {
        val metadataBuilder = MediaMetadataCompat.Builder()
            .putString(MediaMetadataCompat.METADATA_KEY_TITLE, nowPlaying.title)
            .putString(MediaMetadataCompat.METADATA_KEY_ARTIST, nowPlaying.artist)
            .putString(MediaMetadataCompat.METADATA_KEY_ALBUM, nowPlaying.album)
            .putLong(MediaMetadataCompat.METADATA_KEY_DURATION, (nowPlaying.duration * 1000).toLong())
        if (nowPlaying.cover != null) {
            metadataBuilder.putBitmap(MediaMetadataCompat.METADATA_KEY_ALBUM_ART, nowPlaying.cover)
        }
        mediaSession.setMetadata(metadataBuilder.build())

        val state = PlaybackStateCompat.Builder()
            .setActions(
                PlaybackStateCompat.ACTION_PLAY or
                    PlaybackStateCompat.ACTION_PAUSE or
                    PlaybackStateCompat.ACTION_PLAY_PAUSE or
                    PlaybackStateCompat.ACTION_SKIP_TO_NEXT or
                    PlaybackStateCompat.ACTION_SKIP_TO_PREVIOUS,
            )
            .setState(
                if (nowPlaying.playing) PlaybackStateCompat.STATE_PLAYING else PlaybackStateCompat.STATE_PAUSED,
                (nowPlaying.position * 1000).toLong(),
                if (nowPlaying.playing) 1f else 0f,
            )
            .build()
        mediaSession.setPlaybackState(state)
        mediaSession.isActive = true
    }

    private fun buildNotification(nowPlaying: NowPlaying): Notification {
        val playing = nowPlaying.playing
        val playPauseAction = NotificationCompat.Action(
            if (playing) android.R.drawable.ic_media_pause else android.R.drawable.ic_media_play,
            if (playing) "Pause" else "Play",
            actionPendingIntent(if (playing) ACTION_PAUSE else ACTION_PLAY),
        )
        val nextAction = NotificationCompat.Action(
            android.R.drawable.ic_media_next,
            "Next",
            actionPendingIntent(ACTION_NEXT),
        )
        val prevAction = NotificationCompat.Action(
            android.R.drawable.ic_media_previous,
            "Previous",
            actionPendingIntent(ACTION_PREVIOUS),
        )

        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle(nowPlaying.title)
            .setContentText(nowPlaying.artist)
            .setContentIntent(contentPendingIntent())
            .setLargeIcon(nowPlaying.cover)
            .setSmallIcon(android.R.drawable.ic_media_play)
            .setCategory(NotificationCompat.CATEGORY_TRANSPORT)
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .setOngoing(playing)
            .setOnlyAlertOnce(true)
            .addAction(prevAction)
            .addAction(playPauseAction)
            .addAction(nextAction)
            .setStyle(
                androidx.media.app.NotificationCompat.MediaStyle()
                    .setMediaSession(mediaSession.sessionToken)
                    .setShowActionsInCompactView(0, 1, 2),
            )
            .build()
    }

    private fun contentPendingIntent(): PendingIntent? {
        val intent = packageManager.getLaunchIntentForPackage(packageName) ?: return null
        val flags = PendingIntent.FLAG_UPDATE_CURRENT or
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_IMMUTABLE else 0
        return PendingIntent.getActivity(this, 0, intent, flags)
    }

    private fun actionPendingIntent(action: String): PendingIntent {
        val intent = Intent(this, PlaybackService::class.java).setAction(action)
        val flags = PendingIntent.FLAG_UPDATE_CURRENT or
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_IMMUTABLE else 0
        return PendingIntent.getService(this, action.hashCode(), intent, flags)
    }

    private fun loadBitmapCached(url: String?): Bitmap? {
        if (url == cachedCoverUrl) return cachedCover
        val bitmap = url?.let { loadBitmap(it) }
        cachedCoverUrl = url
        cachedCover = bitmap
        return bitmap
    }

    private fun loadBitmap(url: String): Bitmap? = try {
        val bytes = URL(url).openConnection().run {
            connectTimeout = COVER_FETCH_TIMEOUT_MS
            readTimeout = COVER_FETCH_TIMEOUT_MS
            getInputStream().use { it.readBytes() }
        }
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
        val options = BitmapFactory.Options().apply {
            inSampleSize = downsampleFactor(bounds.outWidth, bounds.outHeight, COVER_MAX_DIMENSION)
        }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
    } catch (e: Exception) {
        null
    } catch (e: OutOfMemoryError) {
        null
    }

    private fun downsampleFactor(width: Int, height: Int, maxDimension: Int): Int {
        var factor = 1
        while (width / (factor * 2) >= maxDimension && height / (factor * 2) >= maxDimension) {
            factor *= 2
        }
        return factor
    }
}
