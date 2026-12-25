package se.ferrite.browser.sync

import android.content.Context
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import se.ferrite.browser.Session
import se.ferrite.browser.app

/** The app's database, settings and tabs as the engine sees them. */
class SyncHost(private val ctx: Context) : HostCallbacks {
    override fun instance(): String = ctx.app.db.instanceId()

    override fun local(want: String): String {
        val w = SyncJson.collections(JSONObject(want))
        val app = ctx.app
        // Failures throw: a partial answer would count as deletions.
        return SyncJson.local(
            if (w.bookmarks) app.db.allBookmarks() else null,
            if (w.history) app.db.recentHistory(System.currentTimeMillis() - HISTORY_AGE_MS, HISTORY_MAX) else null,
            if (w.settings) app.settings.shared() else null,
            if (w.tabs) tabs() else null,
        )
    }

    /** The open tabs; without a browser window (background sync) the saved ones. There are no private tabs. */
    private fun tabs(): List<RemoteTab> = SyncManager.openTabs
        ?: Session.load(ctx.app.settings)?.tabs?.map { RemoteTab(it.first, it.second) }.orEmpty()

    override fun apply(changes: String) {
        val o = JSONObject(changes)
        val app = ctx.app
        val settings = o.optJSONObject("settings")?.takeIf { it.length() > 0 }
        var browsing = false
        try {
            app.db.applySync(SyncJson.bookmarkChanges(o), SyncJson.historyChanges(o)) {
                if (settings != null) {
                    val before = app.settings.shared()
                    app.settings.applyShared(settings)
                    browsing = before.browsingDiffers(app.settings.shared())
                }
            }
        } catch (e: Exception) {
            Log.w(TAG, "applying changes", e)
            throw e
        }
        if (settings != null) SyncManager.settingsApplied(browsing)
    }

    override fun received(pages: String) = SyncManager.received(SyncJson.pages(JSONArray(pages)))

    override fun status(status: String) {
        val o = JSONObject(status)
        SyncManager.status(o.getString("type"), o.optString("peer"), o.optString("message"))
    }

    companion object {
        private const val TAG = "Sync"

        /** The engine's limits for history (docs/SYNC.md). */
        private const val HISTORY_MAX = 5000
        private const val HISTORY_AGE_MS = 90L * 24 * 3600 * 1000
    }
}
