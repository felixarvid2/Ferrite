package se.ferrite.browser.sync

import androidx.annotation.StringRes
import se.ferrite.browser.R

/**
 * What the user is told when pairing or sending fails, as `friendly()` in app/src/browser/sync.rs.
 * The engine's own words only go to the log (SyncManager). [message] is the engine's error with its
 * causes, "context: cause".
 */
@StringRes
fun syncErrorText(message: String?): Int {
    val text = message.orEmpty()
    fun says(what: String) = text == what || text.startsWith("$what: ")
    return when {
        text.startsWith("connecting to") -> R.string.sync_error_unreachable
        says("the code was refused") -> R.string.sync_error_refused
        says("not a Ferrite pairing code") || says("no usable address in the code") -> R.string.sync_error_not_a_code
        else -> R.string.sync_error_other
    }
}
