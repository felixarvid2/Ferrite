package se.ferrite.browser

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.w3c.dom.Element
import se.ferrite.browser.sync.syncErrorText
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory

class LocalizationTest {
    @Test
    fun syncErrorsBecomeMessages() {
        // As the engine sends them: the context, then ": " and the causes.
        assertEquals(R.string.sync_error_unreachable, syncErrorText("connecting to 192.168.1.2:47: connection timed out"))
        assertEquals(R.string.sync_error_refused, syncErrorText("the code was refused"))
        assertEquals(R.string.sync_error_refused, syncErrorText("the code was refused: connection closed"))
        assertEquals(R.string.sync_error_not_a_code, syncErrorText("not a Ferrite pairing code"))
        assertEquals(R.string.sync_error_not_a_code, syncErrorText("no usable address in the code"))
        assertEquals(R.string.sync_error_other, syncErrorText("unknown method x"))
        assertEquals(R.string.sync_error_other, syncErrorText(null))
    }

    @Test
    fun videoZoomWordsAreReplaced() {
        // Unit tests run in the app module's folder.
        val script = File("../../resources/media/video-zoom.js").readText()
        val out = localizeVideoZoom(script, "Ursprunglig", "Fyller 'skärmen'")
        assertTrue(out.contains("return \"Ursprunglig\";"))
        assertTrue(out.contains("return \"Fyller 'skärmen'\";"))
        assertFalse(out.contains("'Zoomed to fill'"))
    }

    /** Lint's HardcodedText does not look at the app: attributes of res/xml (preferences). */
    @Test
    fun xmlHasNoHardcodedText() {
        val shown = setOf(
            "title", "summary", "summaryOn", "summaryOff", "dialogTitle", "dialogMessage", "positiveButtonText",
            "negativeButtonText", "text", "hint", "contentDescription", "label", "description", "prompt",
        )
        val main = File("src/main")
        val files = listOf("res/xml", "res/layout").flatMap { File(main, it).listFiles().orEmpty().toList() } +
            File(main, "AndroidManifest.xml")
        assertTrue(files.size > 5)
        val factory = DocumentBuilderFactory.newInstance()
        val found = files.flatMap { file ->
            val all = factory.newDocumentBuilder().parse(file).getElementsByTagName("*")
            (0 until all.length).flatMap { i ->
                val attributes = (all.item(i) as Element).attributes
                (0 until attributes.length).map { attributes.item(it) }
                    .filter { it.nodeName.substringAfter(':') in shown }
                    .filter { !it.nodeValue.startsWith("@") && !it.nodeValue.startsWith("?") }
                    .map { "${file.name}: ${it.nodeName}=\"${it.nodeValue}\"" }
            }
        }
        assertEquals(emptyList<String>(), found)
    }
}
