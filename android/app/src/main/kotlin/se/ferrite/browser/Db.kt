package se.ferrite.browser

import android.content.ContentValues
import android.content.Context
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteOpenHelper
import se.ferrite.browser.sync.BookmarkChange
import se.ferrite.browser.sync.HistoryChange
import se.ferrite.browser.sync.Visit
import java.util.UUID
import java.util.concurrent.Executors

data class Entry(val id: Long, val url: String, val title: String, val time: Long)

/** History, bookmarks and per-site permission decisions in one SQLite file. Writes run on a background thread. */
class Db(ctx: Context) : SQLiteOpenHelper(ctx.applicationContext, "ferrite.db", null, 2) {
    private val writer = Executors.newSingleThreadExecutor { r -> Thread(r, "db-writer").apply { isDaemon = true } }

    /** Called on the writer thread after a change made here (not by sync). */
    @Volatile var onChanged: (() -> Unit)? = null

    override fun onCreate(db: SQLiteDatabase) {
        db.execSQL("CREATE TABLE history (id INTEGER PRIMARY KEY, url TEXT NOT NULL UNIQUE, title TEXT NOT NULL DEFAULT '', last_visit INTEGER NOT NULL, visits INTEGER NOT NULL DEFAULT 1)")
        db.execSQL("CREATE TABLE bookmarks (id INTEGER PRIMARY KEY, url TEXT NOT NULL UNIQUE, title TEXT NOT NULL DEFAULT '', added INTEGER NOT NULL)")
        db.execSQL("CREATE TABLE permissions (origin TEXT NOT NULL, perm TEXT NOT NULL, allow INTEGER NOT NULL, PRIMARY KEY (origin, perm))")
        createMeta(db)
    }

    override fun onUpgrade(db: SQLiteDatabase, oldVersion: Int, newVersion: Int) {
        if (oldVersion < 2) createMeta(db)
    }

    /** Version 2: a random id of this database, so that sync knows a new one from an emptied one. */
    private fun createMeta(db: SQLiteDatabase) {
        db.execSQL("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
        db.execSQL("INSERT INTO meta (key, value) VALUES ('instance', ?)", arrayOf(UUID.randomUUID().toString()))
    }

    private fun async(block: SQLiteDatabase.() -> Unit) {
        writer.execute {
            runCatching { writableDatabase.block() }.onSuccess { onChanged?.invoke() }
        }
    }

    // --- history ---

    fun addVisit(url: String, title: String) {
        if (!Urls.isWeb(url)) return
        val now = System.currentTimeMillis()
        async {
            execSQL(
                "INSERT INTO history (url, title, last_visit) VALUES (?, ?, ?) " +
                    "ON CONFLICT(url) DO UPDATE SET last_visit = excluded.last_visit, visits = visits + 1, " +
                    "title = CASE WHEN excluded.title != '' THEN excluded.title ELSE title END",
                arrayOf<Any?>(url, title, now),
            )
        }
    }

    fun updateTitle(url: String, title: String) {
        if (title.isEmpty() || !Urls.isWeb(url)) return
        async { execSQL("UPDATE history SET title = ? WHERE url = ?", arrayOf(title, url)) }
    }

    fun history(query: String, limit: Int = 300): List<Entry> = list("history", "last_visit", query, limit)

    fun deleteHistory(id: Long) = async { delete("history", "id = ?", arrayOf(id.toString())) }

    fun clearHistory() = async { delete("history", null, null) }

    /** Most visited pages, for the new-tab page. */
    fun topSites(limit: Int): List<Entry> = readableDatabase.rawQuery(
        "SELECT id, url, title, last_visit FROM history ORDER BY visits DESC, last_visit DESC LIMIT ?",
        arrayOf(limit.toString()),
    ).use { c -> generateSequence { if (c.moveToNext()) Entry(c.getLong(0), c.getString(1), c.getString(2), c.getLong(3)) else null }.toList() }

    // --- bookmarks ---

    fun bookmarks(query: String): List<Entry> = list("bookmarks", "added", query, 500)

    fun isBookmarked(url: String): Boolean = readableDatabase.rawQuery("SELECT 1 FROM bookmarks WHERE url = ?", arrayOf(url)).use { it.moveToFirst() }

    /** Adds the bookmark, or removes it if it exists. Returns true if it is now bookmarked. */
    fun toggleBookmark(url: String, title: String): Boolean {
        if (!Urls.isWeb(url)) return false
        val had = isBookmarked(url)
        async {
            if (had) delete("bookmarks", "url = ?", arrayOf(url))
            else insertWithOnConflict("bookmarks", null, ContentValues().apply {
                put("url", url)
                put("title", title)
                put("added", System.currentTimeMillis())
            }, SQLiteDatabase.CONFLICT_IGNORE)
        }
        return !had
    }

    fun deleteBookmark(id: Long) = async { delete("bookmarks", "id = ?", arrayOf(id.toString())) }

    private fun list(table: String, order: String, query: String, limit: Int): List<Entry> {
        val like = "%" + query.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_") + "%"
        val col = if (table == "history") "last_visit" else "added"
        return readableDatabase.rawQuery(
            "SELECT id, url, title, $col FROM $table WHERE url LIKE ? ESCAPE '\\' OR title LIKE ? ESCAPE '\\' ORDER BY $order DESC LIMIT ?",
            arrayOf(like, like, limit.toString()),
        ).use { c -> generateSequence { if (c.moveToNext()) Entry(c.getLong(0), c.getString(1), c.getString(2), c.getLong(3)) else null }.toList() }
    }

    /** Address-bar suggestions: bookmarks first, then history. */
    fun suggest(query: String, limit: Int = 8): List<Entry> {
        if (query.isBlank()) return emptyList()
        val seen = HashSet<String>()
        return (bookmarks(query).take(limit) + history(query, limit * 2)).filter { seen.add(it.url) }.take(limit)
    }

    // --- sync (se.ferrite.browser.sync): everything here throws on failure ---

    fun instanceId(): String = readableDatabase.rawQuery("SELECT value FROM meta WHERE key = 'instance'", null).use {
        check(it.moveToFirst()) { "the database has no id" }
        it.getString(0)
    }

    /** Every bookmark as (url, title). */
    fun allBookmarks(): List<Pair<String, String>> = readableDatabase.rawQuery("SELECT url, title FROM bookmarks ORDER BY added, id", null)
        .use { c -> generateSequence { if (c.moveToNext()) c.getString(0) to c.getString(1) else null }.toList() }

    /** The newest [limit] history entries visited since [since]. */
    fun recentHistory(since: Long, limit: Int): List<Visit> = readableDatabase.rawQuery(
        "SELECT url, title, last_visit, visits FROM history WHERE last_visit >= ? ORDER BY last_visit DESC LIMIT ?",
        arrayOf(since.toString(), limit.toString()),
    ).use { c -> generateSequence { if (c.moveToNext()) Visit(c.getString(0), c.getString(1), c.getLong(2), c.getLong(3)) else null }.toList() }

    /** Make the changes from another device, and [alongside], in one transaction. */
    fun applySync(bookmarks: List<BookmarkChange>, history: List<HistoryChange>, alongside: () -> Unit) {
        val db = writableDatabase
        db.beginTransaction()
        try {
            for ((url, title) in bookmarks) {
                if (title == null) {
                    db.delete("bookmarks", "url = ?", arrayOf(url))
                } else if (db.update("bookmarks", ContentValues().apply { put("title", title) }, "url = ?", arrayOf(url)) == 0) {
                    db.insertOrThrow("bookmarks", null, ContentValues().apply {
                        put("url", url)
                        put("title", title)
                        put("added", System.currentTimeMillis())
                    })
                }
            }
            for ((url, visit) in history) {
                if (visit == null) {
                    db.delete("history", "url = ?", arrayOf(url))
                    continue
                }
                val values = ContentValues().apply {
                    put("url", url)
                    put("title", visit.title)
                    put("last_visit", visit.last)
                    put("visits", visit.count)
                }
                if (db.update("history", values, "url = ?", arrayOf(url)) == 0) db.insertOrThrow("history", null, values)
            }
            alongside()
            db.setTransactionSuccessful()
        } finally {
            db.endTransaction()
        }
    }

    // --- site permissions ---

    /** null = not decided yet (ask). */
    fun permission(origin: String, perm: String): Boolean? = readableDatabase.rawQuery(
        "SELECT allow FROM permissions WHERE origin = ? AND perm = ?", arrayOf(origin, perm),
    ).use { if (it.moveToFirst()) it.getInt(0) != 0 else null }

    fun setPermission(origin: String, perm: String, allow: Boolean) = async {
        execSQL("INSERT OR REPLACE INTO permissions (origin, perm, allow) VALUES (?, ?, ?)", arrayOf<Any?>(origin, perm, if (allow) 1 else 0))
    }

    fun clearPermissions() = async { delete("permissions", null, null) }
}
