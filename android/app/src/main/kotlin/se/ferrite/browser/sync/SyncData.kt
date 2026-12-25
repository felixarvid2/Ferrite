package se.ferrite.browser.sync

import org.json.JSONArray
import org.json.JSONObject

/** The JSON of the sync engine as Kotlin values. No Android classes, so it runs in unit tests. */

class SyncException(message: String) : Exception(message)

data class Device(val id: String, val name: String, val kind: String, val connected: Boolean, val lastSync: Long)

data class RemoteTab(val url: String, val title: String)

data class RemoteDevice(val id: String, val name: String, val at: Long, val tabs: List<RemoteTab>)

data class ReceivedPage(val from: String, val url: String, val title: String)

data class Collections(val bookmarks: Boolean, val history: Boolean, val tabs: Boolean, val settings: Boolean) {
    fun toJson(): JSONObject = JSONObject().put("bookmarks", bookmarks).put("history", history).put("tabs", tabs).put("settings", settings)
}

/** A history row as the engine knows it. */
data class Visit(val url: String, val title: String, val last: Long, val count: Long)

/** [title] null = delete the bookmark with this address. */
data class BookmarkChange(val url: String, val title: String?)

/** [visit] null = delete the history entry with this address. */
data class HistoryChange(val url: String, val visit: Visit?)

/**
 * The shared settings Android has (docs/SYNC.md). [blankHomepage] is the shared value that an empty
 * Android homepage stands for: "" or the desktop's new-tab address.
 */
data class SharedSettings(
    val searchEngine: String,
    val homepage: String,
    val blankHomepage: String,
    val adblock: Boolean,
    val exceptions: Set<String>,
) {
    fun toJson(): JSONObject = JSONObject()
        .put("search_engine", searchEngine)
        .put("homepage", homepage.ifBlank { blankHomepage })
        .put("adblock_enabled", adblock)
        .put("adblock_exceptions", JSONArray(exceptions.sorted()))

    /** Do [other]'s search engine, home page or ad blocking differ? The user is told when another device did that. */
    fun browsingDiffers(other: SharedSettings): Boolean = searchEngine != other.searchEngine ||
        homepage != other.homepage || adblock != other.adblock || exceptions != other.exceptions

    /** This with the [changes] applied; unknown keys are ignored. */
    fun with(changes: JSONObject): SharedSettings {
        var s = this
        if (changes.has("search_engine")) s = s.copy(searchEngine = changes.getString("search_engine"))
        if (changes.has("homepage")) {
            val page = changes.getString("homepage")
            s = if (page.isEmpty() || page == NEW_TAB) s.copy(homepage = "", blankHomepage = page) else s.copy(homepage = page)
        }
        if (changes.has("adblock_enabled")) s = s.copy(adblock = changes.getBoolean("adblock_enabled"))
        if (changes.has("adblock_exceptions")) s = s.copy(exceptions = changes.getJSONArray("adblock_exceptions").strings().toSet())
        return s
    }

    companion object {
        const val NEW_TAB = "ferrite://newtab/"
    }
}

object SyncJson {
    /** The value of `ok`, or a [SyncException] with the engine's error. */
    fun answer(text: String?): Any? {
        val o = JSONObject(text ?: throw SyncException("no answer"))
        if (o.has("error")) throw SyncException(o.getString("error"))
        return o.opt("ok")
    }

    fun device(o: JSONObject) = Device(
        o.getString("id"), o.getString("name"), o.getString("kind"), o.getBoolean("connected"), o.getLong("last_sync"),
    )

    fun devices(a: JSONArray) = a.objects().map(::device)

    fun remoteDevices(a: JSONArray) = a.objects().map { d ->
        RemoteDevice(
            d.getString("id"),
            d.getString("name"),
            d.getLong("at"),
            d.getJSONArray("tabs").objects().map { RemoteTab(it.getString("url"), it.getString("title")) },
        )
    }

    fun collections(o: JSONObject) =
        Collections(o.getBoolean("bookmarks"), o.getBoolean("history"), o.getBoolean("tabs"), o.getBoolean("settings"))

    fun pages(a: JSONArray) = a.objects().map { ReceivedPage(it.getString("from"), it.getString("url"), it.getString("title")) }

    fun pagesJson(pages: List<ReceivedPage>): String =
        JSONArray(pages.map { JSONObject().put("from", it.from).put("url", it.url).put("title", it.title) }).toString()

    /** The `Local` answer; a null argument is a collection that takes no part. */
    fun local(
        bookmarks: List<Pair<String, String>>?,
        history: List<Visit>?,
        settings: SharedSettings?,
        tabs: List<RemoteTab>?,
    ): String {
        val o = JSONObject()
        if (bookmarks != null) {
            val rows = JSONArray(bookmarks.map { (url, title) -> JSONObject().put("url", url).put("title", title) })
            o.put("bookmarks", JSONObject().put("Flat", rows))
        }
        if (history != null) {
            o.put("history", JSONArray(history.map { JSONObject().put("url", it.url).put("title", it.title).put("last", it.last).put("count", it.count) }))
        }
        if (settings != null) o.put("settings", settings.toJson())
        if (tabs != null) o.put("tabs", JSONArray(tabs.map { JSONObject().put("url", it.url).put("title", it.title) }))
        return o.toString()
    }

    /** `Changes.bookmarks` for a flat database. Anything else is an error: the engine must not think it was done. */
    fun bookmarkChanges(changes: JSONObject): List<BookmarkChange> = changes.getJSONArray("bookmarks").objects().map { op ->
        val put = op.optJSONObject("Put")
        if (put != null) {
            BookmarkChange(put.getString("url"), put.getString("title"))
        } else {
            BookmarkChange(op.getJSONObject("Remove").getString("url"), null)
        }
    }

    fun historyChanges(changes: JSONObject): List<HistoryChange> = changes.getJSONArray("history").objects().map { op ->
        val put = op.optJSONObject("Put")
        if (put != null) {
            val v = Visit(put.getString("url"), put.getString("title"), put.getLong("last"), put.getLong("count"))
            HistoryChange(v.url, v)
        } else {
            HistoryChange(op.getJSONObject("Remove").getString("url"), null)
        }
    }
}

private fun JSONArray.objects() = (0 until length()).map { getJSONObject(it) }

private fun JSONArray.strings() = (0 until length()).map { getString(it) }
