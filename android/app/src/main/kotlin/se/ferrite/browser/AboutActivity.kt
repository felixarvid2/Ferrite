package se.ferrite.browser

import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.method.LinkMovementMethod
import android.view.Gravity
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.activity.enableEdgeToEdge
import androidx.appcompat.app.AlertDialog
import androidx.appcompat.app.AppCompatActivity
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import se.ferrite.browser.adblock.AdBlocker

class AboutActivity : AppCompatActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        title = getString(R.string.about_title)
        val pad = (16 * resources.displayMetrics.density).toInt()
        val col = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL; setPadding(pad, pad, pad, pad) }
        val scroll = ScrollView(this).apply { addView(col) }
        setContentView(scroll)
        ViewCompat.setOnApplyWindowInsetsListener(scroll) { v, insets ->
            val b = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
            v.setPadding(b.left, b.top, b.right, b.bottom)
            WindowInsetsCompat.CONSUMED
        }

        fun text(s: CharSequence, size: Float = 14f, bold: Boolean = false) = TextView(this).apply {
            text = s
            textSize = size
            if (bold) setTypeface(typeface, android.graphics.Typeface.BOLD)
            setPadding(0, pad / 2, 0, pad / 2)
            movementMethod = LinkMovementMethod.getInstance()
            setTextIsSelectable(true)
        }
        col.addView(text(getString(R.string.about_heading), 24f, true))
        col.addView(text(getString(R.string.about_version, BuildConfig.VERSION_NAME)))
        col.addView(text(getString(R.string.about_web_engine, webViewVersion())))
        val engine = when {
            !AdBlocker.available -> R.string.about_adblock_missing
            AdBlocker.ready -> R.string.about_adblock_active
            else -> R.string.about_adblock_loaded
        }
        col.addView(text(getString(engine)))
        val status = text(updateText())
        col.addView(status)
        col.addView(Button(this).apply {
            setText(R.string.about_check_now)
            setOnClickListener {
                app.checkForUpdate(force = true) { Handler(Looper.getMainLooper()).post { status.text = updateText() } }
                status.setText(R.string.about_checking)
            }
        }, LinearLayout.LayoutParams(-2, -2).apply { gravity = Gravity.START })

        col.addView(text(getString(R.string.about_licences), 18f, true))
        col.addView(text(getString(R.string.about_licence_ferrite)))
        col.addView(text(getString(R.string.about_licence_adblock, getString(R.string.url_adblock_rust))))
        col.addView(text(getString(R.string.about_licence_lists, getString(R.string.url_ubo), getString(R.string.url_easylist))))
        col.addView(Button(this).apply {
            setText(R.string.about_ubo_licence_button)
            setOnClickListener { showAsset("LICENSE-uBlock-Origin.txt", getString(R.string.about_ubo_licence_title)) }
        }, LinearLayout.LayoutParams(-2, -2))
        col.addView(text(getString(R.string.about_licence_webview, getString(R.string.url_chromium_licence))))
        col.addView(text(getString(R.string.sync_licences)))
        col.addView(text(getString(R.string.about_no_extensions)))
    }

    private fun updateText(): String {
        val u = app.settings.update
        return when {
            u != null -> getString(R.string.about_update_available, u.first)
            app.settings.lastUpdateCheck == 0L -> getString(R.string.about_update_never)
            else -> getString(R.string.about_update_daily)
        }
    }

    private fun webViewVersion(): String =
        androidx.webkit.WebViewCompat.getCurrentWebViewPackage(this)?.versionName ?: getString(R.string.about_web_engine_unknown)

    private fun showAsset(name: String, title: String) {
        val text = try {
            assets.open(name).bufferedReader().use { it.readText() }
        } catch (_: Exception) {
            getString(R.string.licence_not_found)
        }
        val tv = TextView(this).apply {
            this.text = text
            textSize = 11f
            setTextIsSelectable(true)
            setPadding(32, 16, 32, 16)
        }
        AlertDialog.Builder(this).setTitle(title).setView(ScrollView(this).apply { addView(tv) })
            .setPositiveButton(R.string.close, null).show()
    }
}
