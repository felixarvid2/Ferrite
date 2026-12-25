package se.ferrite.browser

import org.json.JSONObject

/** resources/media/video-zoom.js with its two words in the user's language, as inject.rs does on the desktop. */
fun localizeVideoZoom(script: String, original: String, zoomedToFill: String): String = script
    .replace("'Original'", JSONObject.quote(original))
    .replace("'Zoomed to fill'", JSONObject.quote(zoomedToFill))
