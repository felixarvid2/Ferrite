package se.ferrite.browser

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test
import se.ferrite.browser.sync.BookmarkChange
import se.ferrite.browser.sync.HistoryChange
import se.ferrite.browser.sync.ReceivedPage
import se.ferrite.browser.sync.RemoteTab
import se.ferrite.browser.sync.SharedSettings
import se.ferrite.browser.sync.SyncException
import se.ferrite.browser.sync.SyncJson
import se.ferrite.browser.sync.Visit

class SyncDataTest {
    private val settings = SharedSettings("google", "", SharedSettings.NEW_TAB, true, setOf("b.com", "a.com"))

    @Test fun sharedSettingsUseTheSharedKeysAndForms() {
        val o = settings.toJson()
        assertEquals(setOf("search_engine", "homepage", "adblock_enabled", "adblock_exceptions"), o.keys().asSequence().toSet())
        assertEquals("ferrite://newtab/", o.getString("homepage"))
        assertEquals("""["a.com","b.com"]""", o.getJSONArray("adblock_exceptions").toString())
    }

    @Test fun searchHomepageAndBlockingChangesAreTold() {
        assertEquals(false, settings.browsingDiffers(settings.copy(blankHomepage = "")))
        for (changed in listOf(
            settings.copy(searchEngine = "bing"),
            settings.copy(homepage = "https://h.example/"),
            settings.copy(adblock = false),
            settings.copy(exceptions = setOf("a.com")),
        )) {
            assertEquals(true, settings.browsingDiffers(changed))
        }
    }

    /** What another device sends must be reported back exactly, or it would be sent out again. */
    @Test fun appliedValuesAreReportedAsReceived() {
        for (homepage in listOf("", "ferrite://newtab/", "https://home.example/")) {
            val changes = JSONObject()
                .put("search_engine", "bing")
                .put("homepage", homepage)
                .put("adblock_enabled", false)
                .put("adblock_exceptions", JSONArray(listOf("c.com")))
                .put("theme", "dark")
            val after = settings.with(changes).toJson()
            assertEquals("bing", after.getString("search_engine"))
            assertEquals(homepage, after.getString("homepage"))
            assertEquals(false, after.getBoolean("adblock_enabled"))
            assertEquals("""["c.com"]""", after.getJSONArray("adblock_exceptions").toString())
        }
        assertEquals("", settings.with(JSONObject().put("homepage", "ferrite://newtab/")).homepage)
        assertEquals(settings, settings.with(JSONObject()))
    }

    @Test fun localAnswerHasOnlyTheWantedCollections() {
        val full = JSONObject(
            SyncJson.local(
                listOf("https://a.com/" to "A"),
                listOf(Visit("https://b.com/", "B", 5, 2)),
                settings,
                listOf(RemoteTab("https://c.com/", "C")),
            ),
        )
        assertEquals("A", full.getJSONObject("bookmarks").getJSONArray("Flat").getJSONObject(0).getString("title"))
        assertEquals(2, full.getJSONArray("history").getJSONObject(0).getInt("count"))
        assertEquals("https://c.com/", full.getJSONArray("tabs").getJSONObject(0).getString("url"))
        // No bookmarks is still a flat database.
        assertEquals("""{"bookmarks":{"Flat":[]}}""", SyncJson.local(emptyList(), null, null, null))
        assertEquals("{}", SyncJson.local(null, null, null, null))
    }

    @Test fun changesAreRead() {
        val changes = JSONObject(
            """{"bookmarks":[{"Put":{"url":"https://a.com/","title":"A"}},{"Remove":{"url":"https://b.com/"}}],
                "history":[{"Put":{"url":"https://c.com/","title":"C","last":9,"count":3}},{"Remove":{"url":"https://d.com/"}}],
                "settings":{}}""",
        )
        assertEquals(listOf(BookmarkChange("https://a.com/", "A"), BookmarkChange("https://b.com/", null)), SyncJson.bookmarkChanges(changes))
        val history = SyncJson.historyChanges(changes)
        assertEquals(HistoryChange("https://c.com/", Visit("https://c.com/", "C", 9, 3)), history[0])
        assertNull(history[1].visit)
        // A step meant for the desktop's tree must fail, not be skipped.
        val tree = JSONObject("""{"bookmarks":[{"Delete":{"id":"x"}}]}""")
        assertThrows(Exception::class.java) { SyncJson.bookmarkChanges(tree) }
    }

    @Test fun answersAndPages() {
        assertEquals(true, SyncJson.answer("""{"ok":true}"""))
        assertThrows(SyncException::class.java) { SyncJson.answer("""{"error":"no"}""") }
        assertThrows(SyncException::class.java) { SyncJson.answer(null) }
        val pages = listOf(ReceivedPage("dev", "https://a.com/", "A"))
        assertEquals(pages, SyncJson.pages(JSONArray(SyncJson.pagesJson(pages))))
        val device = SyncJson.device(JSONObject("""{"id":"i","name":"Desk","kind":"computer","connected":true,"last_sync":7}"""))
        assertEquals("Desk", device.name)
        assertEquals(7L, device.lastSync)
    }
}
