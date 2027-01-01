package dev.dvjn.ears

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.PersistableBundle
import android.text.InputType
import java.text.BreakIterator

fun isPassword(inputType: Int): Boolean {
    val variation = inputType and InputType.TYPE_MASK_VARIATION
    return when (inputType and InputType.TYPE_MASK_CLASS) {
        InputType.TYPE_CLASS_TEXT ->
            variation == InputType.TYPE_TEXT_VARIATION_PASSWORD ||
                variation == InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD ||
                variation == InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD
        InputType.TYPE_CLASS_NUMBER -> variation == InputType.TYPE_NUMBER_VARIATION_PASSWORD
        else -> false
    }
}

/** A field for words: not a password, and not a number, phone number or date (often PINs and cards). */
fun takesWords(inputType: Int): Boolean = when (inputType and InputType.TYPE_MASK_CLASS) {
    InputType.TYPE_CLASS_NUMBER, InputType.TYPE_CLASS_PHONE, InputType.TYPE_CLASS_DATETIME -> false
    else -> !isPassword(inputType)
}

/** [text] with a space in front if it would stick to what is [before] the cursor. */
fun spaced(text: String, before: CharSequence?): String =
    if (before.isNullOrEmpty() || before.last().isWhitespace()) text else " $text"

/** How long the last character of [text] is, with all that belongs to an emoji or an accent. */
fun lastCharacter(text: CharSequence): Int = BreakIterator.getCharacterInstance().run {
    setText(text.toString())
    last() - maxOf(previous(), 0)
}

/**
 * Whether [text] shows up before the cursor, as [before] reads it there.
 * Gives a slow app some time.
 */
fun arrived(text: String, before: () -> CharSequence?): Boolean = (1..ARRIVE_CHECKS).any {
    (before()?.let { now -> endsWith(now, text) } == true).also { ok -> if (!ok) Thread.sleep(ARRIVE_CHECK_MS) }
}

/** Web pages keep some spaces as no-break spaces. */
fun endsWith(now: CharSequence, text: String) = now.toString().replace('\u00A0', ' ').endsWith(text.replace('\u00A0', ' '))

private const val ARRIVE_CHECKS = 5
private const val ARRIVE_CHECK_MS = 100L

const val FIELD_CHANGED = "Copied, because the text field changed"
const val NOT_TAKEN = "This field may not have taken the text. It is copied, ready to paste."

/** Copy, and ask Android not to show the text in its clipboard preview. */
fun Context.copyText(text: String) {
    val clip = ClipData.newPlainText("ears", text)
    clip.description.extras = PersistableBundle().apply { putBoolean("android.content.extra.IS_SENSITIVE", true) }
    getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
}
