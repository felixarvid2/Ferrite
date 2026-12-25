package se.ferrite.browser.sync

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import androidx.core.content.ContextCompat
import se.ferrite.browser.BrowserActivity
import se.ferrite.browser.R
import se.ferrite.browser.Urls

/** Pages received while Ferrite is not in use. A tap opens the page like a link from another app. */
object SyncNotifications {
    private const val CHANNEL = "sync_pages"

    fun allowed(ctx: Context): Boolean {
        val granted = Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
            ContextCompat.checkSelfPermission(ctx, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
        return granted && ctx.getSystemService(NotificationManager::class.java).areNotificationsEnabled()
    }

    fun show(ctx: Context, page: ReceivedPage, from: String?) {
        if (!Urls.isWeb(page.url)) return
        val manager = ctx.getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL, ctx.getString(R.string.sync_channel), NotificationManager.IMPORTANCE_DEFAULT),
        )
        val open = Intent(Intent.ACTION_VIEW, Uri.parse(page.url), ctx, BrowserActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val tap = PendingIntent.getActivity(ctx, page.url.hashCode(), open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        val notification = Notification.Builder(ctx, CHANNEL)
            .setSmallIcon(R.drawable.ic_media_notification)
            .setContentTitle(ctx.getString(R.string.sync_page_from, from ?: ctx.getString(R.string.sync_unknown_device)))
            .setContentText(page.title.ifEmpty { page.url })
            .setContentIntent(tap)
            .setAutoCancel(true)
            .build()
        manager.notify(page.url, 0, notification)
    }
}
