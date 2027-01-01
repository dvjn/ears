package dev.dvjn.ears

import android.text.InputType
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class FieldsTest {
    private val text = InputType.TYPE_CLASS_TEXT
    private val number = InputType.TYPE_CLASS_NUMBER

    @Test
    fun passwordsAreLeftAlone() {
        for (type in listOf(
            text or InputType.TYPE_TEXT_VARIATION_PASSWORD,
            text or InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD,
            text or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS,
            number or InputType.TYPE_NUMBER_VARIATION_PASSWORD,
        )) {
            assertTrue(isPassword(type))
            assertFalse(takesWords(type))
        }
    }

    @Test
    fun onlyFieldsForWordsAreOffered() {
        assertTrue(takesWords(text))
        assertTrue(takesWords(text or InputType.TYPE_TEXT_VARIATION_URI))
        assertTrue(takesWords(text or InputType.TYPE_TEXT_FLAG_MULTI_LINE))
        assertFalse(takesWords(number))
        assertFalse(takesWords(InputType.TYPE_CLASS_PHONE))
        assertFalse(isPassword(number))
    }

    @Test
    fun textDoesNotStickToTheWordBefore() {
        assertEquals("text", spaced("text", null))
        assertEquals("text", spaced("text", ""))
        assertEquals("text", spaced("text", " "))
        assertEquals("text", spaced("text", "\n"))
        assertEquals(" text", spaced("text", "."))
    }

    @Test
    fun arrivalIsReadBeforeTheCursor() {
        assertTrue(arrived("two words.") { "two words." })
        assertTrue(arrived("two words.") { "then two\u00A0words." })
        assertFalse(arrived("two words.") { "two wor" })
        assertFalse(arrived("two words.") { null })
        // A slow app.
        var reads = 0
        assertTrue(arrived("text") { if (++reads < 3) "" else "text" })
    }

    @Test
    fun deletesWholeCharacters() {
        assertEquals(0, lastCharacter(""))
        assertEquals(1, lastCharacter("ab"))
        assertEquals(2, lastCharacter("cafe\u0301"))
        assertEquals(2, lastCharacter("a\uD83D\uDE00"))
        assertEquals("family", 8, lastCharacter("a\uD83D\uDC69\u200D\uD83D\uDC69\u200D\uD83D\uDC67"))
    }
}
