package se.ferrite.browser.sync

import android.annotation.SuppressLint
import android.content.Context
import android.content.SharedPreferences
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.widget.Toast
import org.json.JSONArray
import org.json.JSONObject
import se.ferrite.browser.BrowserActivity
import se.ferrite.browser.R
import se.ferrite.browser.Settings
import se.ferrite.browser.app
import java.io.File
import java.util.concurrent.Executors

/**
 * Sync (docs/SYNC.md) in the app. The engine runs while Ferrite is in use, or briefly for the
 * background job, and only when a device is paired. Everything that can block runs on one thread;
 * answers and observers are called on the main thread.
 */
@SuppressLint("StaticFieldLeak") // The application context, and an activity cleared in onDestroy.
object SyncManager {
    private const val TAG = "Sync"

    /** How long the engine keeps running after the last screen of Ferrite is gone. */
    private const val LINGER_MS = 30_000L

    /** After everything arrived in the background, time for our answers to leave. */
    private const val SETTLE_MS = 3_000L
    private const val MAX_PENDING = 50
    private const val PENDING = "pages"

    private lateinit var ctx: Context
    private val main = Handler(Looper.getMainLooper())
    private val worker = Executors.newSingleThreadExecutor { r -> Thread(r, "sync-calls").apply { isDaemon = true } }

    /** Worker thread only. */
    private var handle = 0L

    /** A screen of Ferrite is visible. */
    @Volatile var inUse = false
        private set

    // Written on the main thread, read by the worker.
    @Volatile private var lingering = false
    @Volatile private var holds = 0

    /** Paired devices, as last read. */
    @Volatile var devices: List<Device> = emptyList()
        private set

    /** Every device a page can be sent to, as id and name: also those reached through another one. */
    @Volatile var targets: List<Pair<String, String>> = emptyList()
        private set

    /** The open tabs as the browser last showed them; null before there was a browser window. */
    @Volatile var openTabs: List<RemoteTab>? = null
        private set

    var browser: BrowserActivity? = null

    private val observers = mutableListOf<() -> Unit>()
    private var job: (() -> Unit)? = null
    private val jobSynced = HashSet<String>()

    val available: Boolean get() = Native.loaded
    val paired: Boolean get() = devices.isNotEmpty()

    private val stopLater = Runnable {
        lingering = false
        worker.execute { update() }
    }

    // Kept here: the preferences only hold a weak reference to their listeners.
    private val settingsListener = SharedPreferences.OnSharedPreferenceChangeListener { _, key ->
        if (key in Settings.SHARED_KEYS) localChanged()
    }

    fun init(context: Context) {
        ctx = context.applicationContext
        ctx.app.settings.prefs.registerOnSharedPreferenceChangeListener(settingsListener)
        ctx.app.db.onChanged = { localChanged() }
    }

    // --- life cycle (main thread) ---

    fun foreground() {
        inUse = true
        lingering = true
        main.removeCallbacks(stopLater)
        worker.execute { update() }
    }

    fun background() {
        inUse = false
        main.postDelayed(stopLater, LINGER_MS)
    }

    /**
     * For the background job: connect, exchange what there is and disconnect, within [timeoutMs].
     * [done] runs on the main thread, unless [cancelSyncOnce] comes first.
     */
    fun syncOnce(timeoutMs: Long, done: () -> Unit) {
        cancelSyncOnce()
        holds++
        jobSynced.clear()
        job = done
        main.postDelayed(finishJob, timeoutMs)
        worker.execute {
            update()
            if (devices.isEmpty()) main.post(finishJob) else request("sync_now")
        }
    }

    private val finishJob: Runnable = Runnable {
        val done = job ?: return@Runnable
        cancelSyncOnce()
        done()
    }

    fun cancelSyncOnce() {
        if (job == null) return
        job = null
        holds--
        main.removeCallbacks(finishJob)
        worker.execute { update() }
    }

    // --- the engine (worker thread) ---

    private fun open(): Boolean {
        if (handle != 0L) return true
        if (!Native.loaded) return false
        handle = Native.open(File(ctx.filesDir, "sync").path, Build.MODEL.orEmpty().ifEmpty { "Android" }, SyncHost(ctx))
        if (handle == 0L) Log.w(TAG, "the sync engine could not be opened")
        return handle != 0L
    }

    private fun request(method: String, args: JSONObject? = null): Any? {
        if (!open()) throw SyncException("sync is not part of this build")
        return SyncJson.answer(Native.call(handle, method, args?.toString().orEmpty()))
    }

    private fun refresh() {
        val peers = SyncJson.devices(request("peers") as JSONArray)
        val others = SyncJson.remoteDevices(request("devices_tabs") as JSONArray)
        val names = others.associate { it.id to it.name } + peers.associate { it.id to it.name }
        targets = names.toList()
        devices = peers
    }

    /** Start or stop the engine as things are now, and tell the observers. */
    private fun update() {
        if (!open()) return
        try {
            refresh()
            val wanted = (lingering || holds > 0) && devices.isNotEmpty()
            request(if (wanted) "start" else "stop")
            refresh()
        } catch (e: Exception) {
            Log.w(TAG, "starting sync", e)
        }
        SyncJobService.schedule(ctx, devices.isNotEmpty() && ctx.app.settings.backgroundReceive)
        main.post { changed() }
    }

    /** Run [block] on the worker and give its result to [done] on the main thread. */
    private fun <T> ask(done: (Result<T>) -> Unit, block: () -> T) {
        worker.execute {
            val result = runCatching(block)
            result.exceptionOrNull()?.let { Log.w(TAG, "sync call failed", it) }
            main.post { done(result) }
        }
    }

    // --- what the screens do ---

    fun pair(code: String, done: (Result<Device>) -> Unit) = ask(done) {
        try {
            SyncJson.device(request("pair", JSONObject().put("code", code.trim())) as JSONObject)
        } finally {
            update()
        }
    }

    fun forget(id: String, done: (Result<Unit>) -> Unit = {}) = ask(done) {
        try {
            request("forget", JSONObject().put("id", id))
            Unit
        } finally {
            update()
        }
    }

    fun sendPage(to: String, url: String, title: String, done: (Result<Unit>) -> Unit) = ask(done) {
        request("send_page", JSONObject().put("to", to).put("url", url).put("title", title))
        update()
    }

    fun devicesTabs(done: (Result<List<RemoteDevice>>) -> Unit) = ask(done) {
        SyncJson.remoteDevices(request("devices_tabs") as JSONArray)
    }

    fun collections(done: (Result<Collections>) -> Unit) = ask(done) {
        SyncJson.collections(request("collections") as JSONObject)
    }

    fun setCollections(c: Collections) = ask<Unit>({}) {
        request("set_collections", c.toJson())
    }

    fun syncNow() = ask<Unit>({}) {
        update()
        request("sync_now")
    }

    /** Read the devices again (a screen opened) or apply a changed background setting. */
    fun reload() = worker.execute { update() }

    /** Synced data changed here. The engine gathers changes for a moment before sending them. */
    fun localChanged() = worker.execute {
        if (handle != 0L) runCatching { request("local_changed") }
    }

    fun tabsChanged(tabs: List<RemoteTab>) {
        if (tabs == openTabs) return
        openTabs = tabs
        localChanged()
    }

    fun observe(observer: () -> Unit) {
        observers.add(observer)
    }

    fun unobserve(observer: () -> Unit) {
        observers.remove(observer)
    }

    private fun changed() = observers.toList().forEach { it() }

    // --- from the engine's threads: nothing here may wait or call the engine ---

    fun status(type: String, peer: String, message: String) {
        if (type == "error") {
            Log.w(TAG, message)
            return
        }
        worker.execute {
            if (handle != 0L) runCatching { refresh() }
            main.post {
                changed()
                if (type == "synced" && job != null) {
                    jobSynced.add(peer)
                    if (jobSynced.size >= devices.size) main.postDelayed(finishJob, SETTLE_MS)
                }
            }
        }
    }

    /** [browsing]: the search engine, home page or ad blocking changed. */
    fun settingsApplied(browsing: Boolean) {
        main.post {
            browser?.syncedSettings()
            if (browsing && inUse) Toast.makeText(ctx, R.string.sync_browsing_changed, Toast.LENGTH_LONG).show()
        }
    }

    private val pendingLock = Any()

    private fun pendingPrefs() = ctx.getSharedPreferences("sync", Context.MODE_PRIVATE)

    private fun pending(): List<ReceivedPage> = SyncJson.pages(JSONArray(pendingPrefs().getString(PENDING, "[]")))

    /** Written before returning: the engine then forgets the pages. */
    fun received(pages: List<ReceivedPage>) {
        synchronized(pendingLock) {
            val all = (pending() + pages).takeLast(MAX_PENDING)
            pendingPrefs().edit().putString(PENDING, SyncJson.pagesJson(all)).commit()
        }
        main.post { deliver() }
    }

    /**
     * Main thread. In use: background tabs. Otherwise: notifications. With neither possible the
     * pages wait for the next time Ferrite is opened.
     */
    fun deliver() {
        val window = browser
        if (inUse && window == null) return
        if (!inUse && !SyncNotifications.allowed(ctx)) return
        val pages = synchronized(pendingLock) {
            pending().also { if (it.isNotEmpty()) pendingPrefs().edit().remove(PENDING).commit() }
        }
        for (page in pages) {
            val from = targets.firstOrNull { it.first == page.from }?.second
            if (inUse) window?.openReceived(page, from) else SyncNotifications.show(ctx, page, from)
        }
    }
}
