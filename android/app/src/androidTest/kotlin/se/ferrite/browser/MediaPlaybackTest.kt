package se.ferrite.browser

import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.webkit.WebView
import androidx.lifecycle.Lifecycle
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.webkit.WebViewFeature
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import java.net.InetAddress
import java.net.ServerSocket
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * Background play and picture-in-picture in the real WebView: a local page plays a looping video with
 * sound; the app reports it through assets/media-bridge.js, keeps it playing when the activity is no
 * longer visible (with the media service running), pauses it when background play is off, and in
 * picture-in-picture shows only the video.
 */
@RunWith(AndroidJUnit4::class)
class MediaPlaybackTest {
    private val ctx = InstrumentationRegistry.getInstrumentation().targetContext
    private val video: ByteArray = InstrumentationRegistry.getInstrumentation().context.assets
        .open("media-test.webm").use { it.readBytes() }
    private lateinit var server: ServerSocket

    private val page = """<!doctype html><html><head><meta name="viewport" content="width=device-width,initial-scale=1">
        <title>media</title></head><body style="margin:0"><h1>Media test</h1>
        <video src="/media-test.webm" loop playsinline style="width:100%"></video>
        <div style="height:3000px"></div>
        <script>window.seenHidden = false;
        document.addEventListener('visibilitychange', function () { if (document.hidden) window.seenHidden = true; });</script>
        </body></html>"""

    @Before fun setUp() {
        assumeTrue("WebView lacks WEB_MESSAGE_LISTENER", WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER))
        assumeTrue("WebView lacks DOCUMENT_START_SCRIPT", WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT))
        ctx.app.settings.prefs.edit().clear().putBoolean("asked_notifications", true).commit()
        server = ServerSocket(0, 10, InetAddress.getByName("127.0.0.1"))
        Thread {
            while (!server.isClosed) {
                try {
                    val s = server.accept()
                    Thread { serve(s) }.start()
                } catch (_: Exception) {
                    break
                }
            }
        }.apply { isDaemon = true }.start()
    }

    @After fun tearDown() {
        server.close()
        MediaService.stop(ctx)
    }

    private fun serve(s: java.net.Socket) = s.use {
        val reader = it.getInputStream().bufferedReader()
        val path = reader.readLine().split(" ")[1]
        val out = it.getOutputStream()
        val (type, body) = when (path) {
            "/" -> "text/html" to page.toByteArray()
            "/media-test.webm" -> "video/webm" to video
            else -> "text/plain" to ByteArray(0)
        }
        out.write("HTTP/1.1 200 OK\r\nContent-Type: $type\r\nContent-Length: ${body.size}\r\nConnection: close\r\n\r\n".toByteArray())
        out.write(body)
        out.flush()
    }

    private fun waitFor(scenario: ActivityScenario<BrowserActivity>, what: String, ms: Long = 30_000, cond: (BrowserActivity) -> Boolean) {
        val end = System.currentTimeMillis() + ms
        var ok = false
        while (System.currentTimeMillis() < end) {
            scenario.onActivity { ok = cond(it) }
            if (ok) return
            Thread.sleep(200)
        }
        throw AssertionError("timed out waiting for $what")
    }

    /** Runs [js] in the page and returns its JSON result (works while the activity is stopped). */
    private fun eval(scenario: ActivityScenario<BrowserActivity>, js: String): String {
        var wv: WebView? = null
        scenario.onActivity { wv = it.current?.webView }
        val latch = CountDownLatch(1)
        var result = ""
        InstrumentationRegistry.getInstrumentation().runOnMainSync {
            wv!!.evaluateJavascript(js) { r ->
                result = r
                latch.countDown()
            }
        }
        assertTrue("evaluateJavascript timed out", latch.await(10, TimeUnit.SECONDS))
        return result
    }

    private fun currentTime(scenario: ActivityScenario<BrowserActivity>) =
        eval(scenario, "document.querySelector('video').currentTime").toDouble()

    private fun launchPlaying(): ActivityScenario<BrowserActivity> {
        val intent = Intent(Intent.ACTION_VIEW, Uri.parse("http://localhost:${server.localPort}/"))
            .setClass(ctx, BrowserActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val scenario = ActivityScenario.launch<BrowserActivity>(intent)
        waitFor(scenario, "page load") { it.current?.webView?.title == "media" && it.current?.loading == false }
        // Autoplay without a tap: the setting applies to pages loaded after it is changed.
        eval(scenario, "window.__beforeReload = true")
        scenario.onActivity {
            it.current!!.webView!!.settings.mediaPlaybackRequiresUserGesture = false
            it.current!!.webView!!.reload()
        }
        val end = System.currentTimeMillis() + 30_000
        while (eval(scenario, "!window.__beforeReload && document.readyState === 'complete'") != "true") {
            if (System.currentTimeMillis() > end) throw AssertionError("timed out waiting for the reload")
            Thread.sleep(200)
        }
        eval(scenario, "window.__played = 'pending'; document.querySelector('video').play().then(() => { window.__played = 'ok'; }, e => { window.__played = String(e); })")
        try {
            waitFor(scenario, "the page to report playback") { it.current!!.media.let { m -> m.playing && m.audible && m.video } }
        } catch (e: AssertionError) {
            // Say where it stopped: the bridge not running, playback failing, or the app not taking the reports.
            val page = eval(
                scenario,
                "(function(){var v=document.querySelector('video');return JSON.stringify({object:typeof window.ferriteMedia," +
                    "bridge:!!window[Symbol.for('ferrite.mediaBridge')],zoom:!!window[Symbol.for('ferrite.videoZoom')]," +
                    "played:window.__played,paused:v.paused,muted:v.muted,volume:v.volume,w:v.videoWidth,ready:v.readyState," +
                    "error:v.error&&v.error.code});})()",
            )
            var app = ""
            scenario.onActivity { a -> app = "media=${a.current?.media} frame=${a.current?.mediaFrame != null}" }
            throw AssertionError("${e.message}; page=$page; $app")
        }
        return scenario
    }

    @Test fun keepsPlayingInTheBackground() {
        ctx.app.settings.prefs.edit().putBoolean(Settings.BACKGROUND_PLAY, true).putBoolean(Settings.PICTURE_IN_PICTURE, false).commit()
        launchPlaying().use { scenario ->
            scenario.onActivity { assertEquals(320, it.current!!.media.width) }
            scenario.moveToState(Lifecycle.State.CREATED)
            waitFor(scenario, "the media service", 10_000) { MediaService.running }
            val t0 = currentTime(scenario)
            Thread.sleep(3_000)
            val t1 = currentTime(scenario)
            assertEquals("false", eval(scenario, "document.querySelector('video').paused"))
            // Loops every 4 s, so compare modulo the length.
            val advanced = (t1 - t0 + 4.0) % 4.0
            assertTrue("video did not advance in the background: $t0 -> $t1", advanced > 1.0)
            // Back in the foreground: the notification goes away.
            scenario.moveToState(Lifecycle.State.RESUMED)
            waitFor(scenario, "the media service to stop", 10_000) { !MediaService.running }
        }
    }

    @Test fun pausesWhenBackgroundPlayIsOff() {
        ctx.app.settings.prefs.edit().putBoolean(Settings.BACKGROUND_PLAY, false).putBoolean(Settings.PICTURE_IN_PICTURE, false).commit()
        launchPlaying().use { scenario ->
            scenario.moveToState(Lifecycle.State.CREATED)
            Thread.sleep(1_500)
            assertFalse(MediaService.running)
            assertEquals("true", eval(scenario, "document.querySelector('video').paused"))
        }
    }

    @Test fun pictureInPictureShowsOnlyTheVideo() {
        assumeTrue("no picture-in-picture", ctx.packageManager.hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE))
        ctx.app.settings.prefs.edit().putBoolean(Settings.BACKGROUND_PLAY, true).putBoolean(Settings.PICTURE_IN_PICTURE, true).commit()
        launchPlaying().use { scenario ->
            scenario.onActivity { it.enterPip() }
            waitFor(scenario, "picture-in-picture", 10_000) { it.isInPictureInPictureMode }
            var layout = ""
            val end = System.currentTimeMillis() + 10_000
            while (System.currentTimeMillis() < end) {
                layout = eval(
                    scenario,
                    "(function(){var v=document.querySelector('video');var r=v.getBoundingClientRect();" +
                        "return [document.documentElement.hasAttribute('data-ferrite-pip'),getComputedStyle(v).position," +
                        "Math.round(r.width)===innerWidth,Math.round(r.height)===innerHeight,v.paused].join(',');})()",
                )
                if (layout.startsWith("\"true,fixed,true,true")) break
                Thread.sleep(300)
            }
            assertEquals("\"true,fixed,true,true,false\"", layout)
            assertFalse(MediaService.running)
        }
    }
}
