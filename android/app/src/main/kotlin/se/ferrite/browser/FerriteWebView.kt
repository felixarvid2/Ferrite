package se.ferrite.browser

import android.content.Context
import android.view.View
import android.webkit.WebView

/**
 * The tabs' WebView. Chromium pauses a playing video (not audio-only media) as soon as the
 * WebView's window is hidden: app in the background, screen off. For background play the window
 * stays "visible" to the page while [keepVisible] says so (asked when the window is hidden).
 */
class FerriteWebView(context: Context) : WebView(context) {
    var keepVisible: () -> Boolean = { false }

    override fun onWindowVisibilityChanged(visibility: Int) {
        super.onWindowVisibilityChanged(if (visibility != View.VISIBLE && keepVisible()) View.VISIBLE else visibility)
    }
}
