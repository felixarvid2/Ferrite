package se.ferrite.browser

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class MediaStateTest {
    @Test fun parsesState() {
        val (s, hello) = MediaState.parse("""{"playing":true,"audible":true,"video":true,"w":1920,"h":1080}""")!!
        assertFalse(hello)
        assertEquals(MediaState(playing = true, audible = true, video = true, width = 1920, height = 1080), s)
        assertTrue(s.background)
        assertTrue(s.pip)
    }

    @Test fun hello() {
        assertEquals(MediaState.IDLE to true, MediaState.parse("""{"hello":true}"""))
    }

    @Test fun mutedOrAudioOnly() {
        val muted = MediaState.parse("""{"playing":true,"audible":false,"video":true,"w":640,"h":360}""")!!.first
        assertFalse(muted.background)
        assertFalse(muted.pip)
        val audio = MediaState.parse("""{"playing":true,"audible":true,"video":false}""")!!.first
        assertTrue(audio.background)
        assertFalse(audio.pip)
        // A video without a size is not a video for picture-in-picture.
        assertFalse(MediaState.parse("""{"playing":true,"audible":true,"video":true,"w":0,"h":0}""")!!.first.video)
    }

    @Test fun rejectsGarbage() {
        assertNull(MediaState.parse(null))
        assertNull(MediaState.parse("not json"))
        assertNull(MediaState.parse("[1,2]"))
        assertNull(MediaState.parse("{\"playing\":true,\"pad\":\"" + "x".repeat(2000) + "\"}"))
        val huge = MediaState.parse("""{"playing":true,"audible":true,"video":true,"w":99999999,"h":-5}""")!!.first
        assertEquals(100_000, huge.width)
        assertEquals(0, huge.height)
        assertFalse(huge.video)
    }

    @Test fun pipRatios() {
        assertEquals(1920 to 1080, MediaState.pipRatio(1920, 1080))
        assertEquals(16 to 9, MediaState.pipRatio(0, 0))
        assertEquals(239 to 100, MediaState.pipRatio(4000, 1000))
        assertEquals(100 to 239, MediaState.pipRatio(100, 1000))
        assertEquals(1080 to 1920, MediaState.pipRatio(1080, 1920))
    }

    @Test fun commands() {
        assertEquals("pause", JSONObject(MediaState.command("pause")).getString("cmd"))
        val seek = JSONObject(MediaState.command("seek", mapOf("by" to -10)))
        assertEquals("seek", seek.getString("cmd"))
        assertEquals(-10, seek.getInt("by"))
    }
}
