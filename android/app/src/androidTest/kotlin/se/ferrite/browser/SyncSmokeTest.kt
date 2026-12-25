package se.ferrite.browser

import android.util.Base64
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import se.ferrite.browser.sync.SyncManager
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * Pairs by code with the test peer on the computer that runs the emulator
 * (android/rust/examples/sync_peer.rs) and checks that its bookmark and the page it sends arrive.
 * Skipped without the `syncCode` argument (the pairing code, base64); ci/emulator-test.sh gives it.
 */
@RunWith(AndroidJUnit4::class)
class SyncSmokeTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val ctx = instrumentation.targetContext

    private fun until(what: String, done: () -> Boolean) {
        val end = System.currentTimeMillis() + 40_000
        while (!done()) {
            assertTrue("timed out waiting for $what", System.currentTimeMillis() < end)
            Thread.sleep(200)
        }
    }

    @Test fun pairsAndReceivesABookmarkAndAPage() {
        val argument = InstrumentationRegistry.getArguments().getString("syncCode")
        assumeTrue("no sync test peer", argument != null)
        val code = String(Base64.decode(argument, Base64.DEFAULT))
        ctx.app.settings.prefs.edit().clear().commit()
        ActivityScenario.launch(BrowserActivity::class.java).use { scenario ->
            val paired = CountDownLatch(1)
            var failure: Throwable? = null
            SyncManager.pair(code) { result ->
                failure = result.exceptionOrNull()
                paired.countDown()
            }
            assertTrue("pairing did not finish", paired.await(30, TimeUnit.SECONDS))
            assertTrue("pairing failed: $failure", failure == null)
            try {
                until("the bookmark") { ctx.app.db.allBookmarks().any { it.first == "http://sync.example.test/bookmark" } }
                until("the sent page") {
                    var there = false
                    scenario.onActivity { a -> there = a.tabs.any { it.url == "http://sync.example.test/sent" } }
                    there
                }
            } finally {
                // The other tests run in the same process: leave nothing paired.
                val forgotten = CountDownLatch(SyncManager.devices.size)
                SyncManager.devices.forEach { d -> SyncManager.forget(d.id) { forgotten.countDown() } }
                forgotten.await(10, TimeUnit.SECONDS)
            }
        }
    }
}
