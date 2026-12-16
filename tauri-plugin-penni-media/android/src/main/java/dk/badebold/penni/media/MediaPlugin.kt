package dk.badebold.penni.media

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.util.Log
import androidx.annotation.Keep
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

@Keep
class UpdateArgs {
    var playing: Boolean = false
    var title: String = ""
    var artist: String = ""
    var album: String = ""
    var coverUrl: String? = null
    var position: Double = 0.0
    var duration: Double = 0.0
}

@TauriPlugin
class MediaPlugin(private val activity: Activity) : Plugin(activity) {
    private var lastLoggedPlaying: Boolean? = null

    companion object {
        private const val TAG = "PenniMedia"
        private const val REQUEST_POST_NOTIFICATIONS = 9001
    }

    override fun load(webView: android.webkit.WebView) {
        super.load(webView)
        Log.i(TAG, "Media plugin loaded")
        PlaybackService.controlListener = { action ->
            trigger("media-control", JSObject().put("action", action))
        }
        // Unlike starting a foreground service (which works regardless), the OS
        // never prompts for this on its own — without it, the media notification
        // is silently dropped even though the foreground service itself still
        // keeps the process alive.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(activity, Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            ActivityCompat.requestPermissions(
                activity,
                arrayOf(Manifest.permission.POST_NOTIFICATIONS),
                REQUEST_POST_NOTIFICATIONS,
            )
        }
    }

    @Command
    fun update(invoke: Invoke) {
        val args = invoke.parseArgs(UpdateArgs::class.java)
        if (lastLoggedPlaying != args.playing) {
            Log.i(TAG, "Playback state changed: playing=${args.playing}, hasTitle=${args.title.isNotBlank()}")
            lastLoggedPlaying = args.playing
        }
        val intent = Intent(activity, PlaybackService::class.java).apply {
            action = PlaybackService.ACTION_UPDATE
            putExtra("playing", args.playing)
            putExtra("title", args.title)
            putExtra("artist", args.artist)
            putExtra("album", args.album)
            putExtra("coverUrl", args.coverUrl)
            putExtra("position", args.position)
            putExtra("duration", args.duration)
        }
        if (args.playing) {
            ContextCompat.startForegroundService(activity, intent)
        } else {
            activity.startService(intent)
        }
        invoke.resolve()
    }

    @Command
    fun clear(invoke: Invoke) {
        activity.stopService(Intent(activity, PlaybackService::class.java))
        invoke.resolve()
    }
}
