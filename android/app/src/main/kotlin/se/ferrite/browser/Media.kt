package se.ferrite.browser

import org.json.JSONObject

/**
 * What a page reports about its media (assets/media-bridge.js): playing, with sound, a video and its
 * size. Used for background play, the media notification and picture-in-picture.
 */
data class MediaState(
    val playing: Boolean = false,
    val audible: Boolean = false,
    val video: Boolean = false,
    val width: Int = 0,
    val height: Int = 0,
) {
    /** Worth continuing when the app is left: something you can hear is playing. */
    val background: Boolean get() = playing && audible

    /** Worth a picture-in-picture window: a video you can hear is playing. */
    val pip: Boolean get() = playing && audible && video

    companion object {
        val IDLE = MediaState()
        private const val MAX_MESSAGE = 1024

        /**
         * A message from the page: a state, or `{"hello":true}` (returns [IDLE] with hello = true).
         * Page content, so anything malformed is null.
         */
        fun parse(data: String?): Pair<MediaState, Boolean>? {
            if (data == null || data.length > MAX_MESSAGE) return null
            return try {
                val o = JSONObject(data)
                if (o.optBoolean("hello")) return IDLE to true
                val w = o.optInt("w").coerceIn(0, 100_000)
                val h = o.optInt("h").coerceIn(0, 100_000)
                MediaState(
                    playing = o.optBoolean("playing"),
                    audible = o.optBoolean("audible"),
                    video = o.optBoolean("video") && w > 0 && h > 0,
                    width = w,
                    height = h,
                ) to false
            } catch (_: Exception) {
                null
            }
        }

        /** Command for the page. */
        fun command(cmd: String, extra: Map<String, Any> = emptyMap()): String =
            JSONObject(extra).put("cmd", cmd).toString()

        /** Aspect ratio for picture-in-picture, within what Android accepts (1:2.39 to 2.39:1). */
        fun pipRatio(w: Int, h: Int): Pair<Int, Int> {
            if (w <= 0 || h <= 0) return 16 to 9
            val r = w.toDouble() / h
            return when {
                r > 2.39 -> 239 to 100
                r < 1 / 2.39 -> 100 to 239
                else -> w to h
            }
        }
    }
}
