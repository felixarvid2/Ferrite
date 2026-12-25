package se.ferrite.browser

import android.content.Context
import android.webkit.CookieManager
import android.webkit.WebStorage
import android.webkit.WebView

/** "Clear browsing data". */
object BrowsingData {
    val labels = listOf(R.string.data_history, R.string.data_cookies, R.string.data_cache, R.string.data_permissions)

    fun clear(ctx: Context, which: BooleanArray) {
        val app = ctx.app
        if (which[0]) app.db.clearHistory()
        if (which[1]) {
            CookieManager.getInstance().removeAllCookies(null)
            CookieManager.getInstance().flush()
            WebStorage.getInstance().deleteAllData()
        }
        if (which[2]) WebView(ctx).apply {
            clearCache(true)
            destroy()
        }
        if (which[3]) app.db.clearPermissions()
    }
}
