package se.ferrite.browser

import android.app.Activity
import android.app.Application
import android.os.Bundle
import se.ferrite.browser.adblock.AdBlocker
import se.ferrite.browser.sync.SyncManager
import kotlin.concurrent.thread

class FerriteApp : Application() {
    lateinit var settings: Settings
        private set
    lateinit var db: Db
        private set

    /** Called when no activity of Ferrite is visible any more (home, another app, screen off), and back. */
    var onBackground: (() -> Unit)? = null
    var onForeground: (() -> Unit)? = null
    private var started = 0

    // Only Ferrite's own screens (not, for example, the test runner's).
    private fun ours(a: Activity) = a.javaClass.name.startsWith("se.ferrite.browser.")

    override fun onCreate() {
        super.onCreate()
        settings = Settings(this)
        db = Db(this)
        SyncManager.init(this)
        // Counting started activities tells leaving the app apart from opening Settings or History.
        registerActivityLifecycleCallbacks(object : ActivityLifecycleCallbacks {
            override fun onActivityStarted(a: Activity) {
                if (ours(a) && started++ == 0) {
                    onForeground?.invoke()
                    SyncManager.foreground()
                }
            }

            override fun onActivityStopped(a: Activity) {
                if (ours(a) && started > 0 && --started == 0) {
                    if (!a.isChangingConfigurations) onBackground?.invoke()
                    SyncManager.background()
                }
            }

            // Not in onCreate: the background sync job starts the process without any screen.
            override fun onActivityCreated(a: Activity, b: Bundle?) {
                if (ours(a)) AdBlocker.start(this@FerriteApp, download = true)
            }
            override fun onActivityResumed(a: Activity) = Unit
            override fun onActivityPaused(a: Activity) = Unit
            override fun onActivitySaveInstanceState(a: Activity, b: Bundle) = Unit
            override fun onActivityDestroyed(a: Activity) = Unit
        })
    }

    /** Daily update check (setting, default on); at most one request a day. */
    fun checkForUpdate(force: Boolean = false, done: (() -> Unit)? = null) {
        if (!settings.updateCheck && !force) return
        val now = System.currentTimeMillis()
        if (!force && !UpdateChecker.isDue(settings.lastUpdateCheck, now)) return
        settings.lastUpdateCheck = now
        thread(name = "update-check", isDaemon = true) {
            try {
                val r = UpdateChecker.fetch(BuildConfig.UPDATE_REPO, BuildConfig.VERSION_NAME)
                settings.update = r?.let { it.version to it.url }
            } catch (_: Exception) {
                // Offline or rate limited: try again tomorrow.
            }
            done?.invoke()
        }
    }

    /** Refresh filter lists if older than a day (engine is rebuilt in the background). */
    fun refreshLists(force: Boolean = false) = AdBlocker.start(this, force = force)
}

val android.content.Context.app: FerriteApp get() = applicationContext as FerriteApp
