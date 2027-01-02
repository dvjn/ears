package dev.dvjn.ears

import android.content.res.Configuration
import android.inputmethodservice.InputMethodService
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.HapticFeedbackConstants
import android.view.KeyEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.widget.Toast
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.PressInteraction
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.captionBar
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.keepScreenOn
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlin.concurrent.thread

/** The voice keyboard: types what is said while it is open into the field, as one text at the end. */
class KeyboardService : InputMethodService(), Dictator.Listener {
    private val main = Handler(Looper.getMainLooper())
    private lateinit var prefs: Prefs
    private lateinit var dictator: Dictator

    private val host = ComposeHost()

    /** Counts the fields that were selected, so text never goes to another one than it was meant for. */
    private var field = 0

    /** The field the running dictation is for. */
    private var target = 0

    /** When listening last began by itself, as the keyboard opened. */
    private var openedAt = -SETTLE_MS

    /** What [onStartInput] last got. */
    private var editor: EditorInfo? = null

    /** What to tell the user about the last dictation. */
    private var status by mutableStateOf("")
    private var copiedAt = 0L

    private var password by mutableStateOf(false)

    /** What Enter does in this field, such as sending; null for a new line. */
    private var action by mutableStateOf<Int?>(null)

    override fun onCreate() {
        super.onCreate()
        prefs = Prefs(this)
        dictator = Dictator(this, this)
    }

    override fun onCreateInputView(): View {
        window.window?.run {
            host.attach(decorView)
            // The background goes on behind the navigation bar, as Android 15 and later always have it.
            if (Build.VERSION.SDK_INT >= 30) {
                WindowCompat.enableEdgeToEdge(this)
                WindowCompat.getInsetsController(this, decorView).isAppearanceLightNavigationBars =
                    !resources.configuration.isNightModeActive
            }
        }
        return ComposeView(this).apply { setContent { EarsTheme { Keyboard() } } }
    }

    @Composable
    private fun Keyboard() {
        val density = LocalDensity.current
        // With gesture navigation Android draws its own buttons to hide and switch
        // keyboards down there, and calls that a caption bar. Not every version
        // says so, but they are always 48 dp high.
        val buttons = WindowInsets(bottom = if (WindowInsets.navigationBars.getBottom(density) > 0) 48.dp else 0.dp)
        val edges = WindowInsets.systemBars.union(WindowInsets.displayCutout).union(buttons)
        val landscape = LocalConfiguration.current.orientation == Configuration.ORIENTATION_LANDSCAPE
        val idle = dictator.state == Dictator.State.Idle
        Surface(color = MaterialTheme.colorScheme.surfaceContainer) {
            Column(
                Modifier
                    .windowInsetsPadding(edges.only(WindowInsetsSides.Horizontal + WindowInsetsSides.Bottom))
                    .padding(8.dp)
                    .then(if (idle) Modifier else Modifier.keepScreenOn()),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (dictator.failure != null) Failed(dictator, Modifier.fillMaxWidth()) else {
                    TailText(
                        when {
                            !idle -> dictator.preview.ifEmpty { dictator.hint }
                            password -> "Not used in password fields"
                            else -> status
                        },
                        news = idle,
                        lines = if (landscape) 1 else 2,
                    )
                    Level({ dictator.level }, Modifier.fillMaxWidth())
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                            if (WindowInsets.captionBar.getBottom(density) == 0) {
                                Key(R.drawable.ic_keyboard, "Switch keyboard") { switchKeyboard() }
                            }
                            Key(R.drawable.ic_left, "Cursor left", repeats = true) {
                                move(KeyEvent.KEYCODE_DPAD_LEFT) { getTextBeforeCursor(1, 0) }
                            }
                            Key(R.drawable.ic_right, "Cursor right", repeats = true) {
                                move(KeyEvent.KEYCODE_DPAD_RIGHT) { getTextAfterCursor(1, 0) }
                            }
                            Key(R.drawable.ic_backspace, "Delete", repeats = true) { delete() }
                        }
                        Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                            Key(R.drawable.ic_space, "Space", weight = 3f) { currentInputConnection?.commitText(" ", 1) }
                            when (action) {
                                EditorInfo.IME_ACTION_SEARCH -> Key(R.drawable.ic_search, "Search") { pressEnter() }
                                EditorInfo.IME_ACTION_SEND -> Key(R.drawable.ic_send, "Send") { pressEnter() }
                                EditorInfo.IME_ACTION_DONE -> Key(R.drawable.ic_done, "Done") { pressEnter() }
                                EditorInfo.IME_ACTION_GO -> Key(R.drawable.ic_next, "Go") { pressEnter() }
                                EditorInfo.IME_ACTION_NEXT -> Key(R.drawable.ic_next, "Next") { pressEnter() }
                                else -> Key(R.drawable.ic_return, "Enter") { pressEnter() }
                            }
                        }
                    }
                    MicButton(dictator.state, off = password && idle, onClick = ::onMic)
                }
            }
        }
    }

    /** One that [repeats] acts when it is touched, and goes on while it is held. */
    @Composable
    private fun RowScope.Key(icon: Int, label: String, weight: Float = 1f, repeats: Boolean = false, act: () -> Unit) {
        val view = LocalView.current
        val touches = remember { MutableInteractionSource() }
        LaunchedEffect(touches) {
            touches.interactions.collectLatest {
                if (it !is PressInteraction.Press) return@collectLatest
                view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                if (!repeats) return@collectLatest
                val at = field
                act()
                delay(ViewConfiguration.getLongPressTimeout().toLong())
                while (field == at && isInputViewShown) {
                    act()
                    delay(ViewConfiguration.getKeyRepeatDelay().toLong())
                }
            }
        }
        FilledTonalIconButton(
            onClick = { if (!repeats) act() },
            // Screen readers click without a touch.
            modifier = Modifier.weight(weight).height(48.dp).semantics { onClick { act(); true } },
            interactionSource = touches,
        ) { Symbol(icon, label) }
    }

    // The extracted-text UI would hide the field in landscape.
    override fun onEvaluateFullscreenMode() = false

    override fun onStartInput(attribute: EditorInfo, restarting: Boolean) {
        super.onStartInput(attribute, restarting)
        // Android passes the same object again when only the screen turned or
        // changed its colors. What an app restarts comes as a new one.
        if (restarting && attribute === editor) return
        editor = attribute
        field++
        if (!restarting) return
        // Nothing tells a restart of the same field from a move to another one in
        // a web page or a Compose app. Many also restart a field right after it
        // is selected, before anyone can have spoken.
        if (SystemClock.elapsedRealtime() - openedAt < SETTLE_MS && takesWords(attribute.inputType)) {
            target = field
        } else {
            dictator.stop("Stopped when the text field changed")
        }
    }

    override fun onFinishInput() {
        field++
        super.onFinishInput()
    }

    override fun onStartInputView(info: EditorInfo, restarting: Boolean) {
        super.onStartInputView(info, restarting)
        password = isPassword(info.inputType)
        action = (info.imeOptions and EditorInfo.IME_MASK_ACTION).takeUnless {
            info.imeOptions and EditorInfo.IME_FLAG_NO_ENTER_ACTION != 0 ||
                it == EditorInfo.IME_ACTION_NONE || it == EditorInfo.IME_ACTION_UNSPECIFIED
        }
        if (!restarting && dictator.state == Dictator.State.Idle) {
            // A text may have been copied after the keyboard closed: say so now.
            if (SystemClock.elapsedRealtime() - copiedAt > COPIED_MS) status = ""
            val ready = dictator.micAllowed() && prefs.source() != null
            if (status.isEmpty() && dictator.failure == null && prefs.autoStart && ready && takesWords(info.inputType)) {
                openedAt = SystemClock.elapsedRealtime()
                start()
            }
        }
    }

    /** The user closed the keyboard or went elsewhere: what was said so far is kept. */
    override fun onFinishInputView(finishingInput: Boolean) {
        dictator.stop(if (finishingInput) "Stopped when the text field changed" else "Stopped when the keyboard closed")
        super.onFinishInputView(finishingInput)
    }

    override fun onDestroy() {
        dictator.close()
        super.onDestroy()
        host.close()
    }

    // ---- Dictation ---------------------------------------------------------

    private fun onMic() {
        when (dictator.state) {
            Dictator.State.Idle -> when {
                !dictator.micAllowed() -> open(MainActivity::class.java, MainActivity.ALLOW_MIC)
                prefs.source() == null -> open(SettingsActivity::class.java)
                else -> start()
            }
            Dictator.State.Listening -> dictator.stop()
            Dictator.State.Working -> {}
        }
    }

    private fun start() {
        target = field
        status = dictator.start() ?: ""
    }

    // The live preview stays out of the field: Android would leave half a text
    // behind in there when the user goes elsewhere.
    override fun onDone(text: String?, note: String?) {
        val ic = connection()
        status = if (ic == null) "" else note ?: ""
        if (text == null) return
        if (ic == null) return copy(text, note, FIELD_CHANGED)
        ic.commitText(spaced(text, ic.getTextBeforeCursor(1, 0)), 1)
        // Reading it back waits for the other app.
        thread(name = "ears-insert") {
            if (arrived(text) { ic.getTextBeforeCursor(text.length, 0) }) return@thread
            main.post { copy(text, note, NOT_TAKEN) }
        }
    }

    private fun copy(text: String, note: String?, why: String) {
        copyText(text)
        copiedAt = SystemClock.elapsedRealtime()
        status = listOfNotNull(note, why).joinToString(". ")
        // Android 13 and later hide this, but show that something was copied.
        if (!isInputViewShown) Toast.makeText(this, status, Toast.LENGTH_LONG).show()
    }

    /** The field the dictation is for, while it is still the selected one. */
    private fun connection() = currentInputConnection?.takeIf {
        field == target && !isPassword(currentInputEditorInfo?.inputType ?: 0)
    }

    // ---- Keys --------------------------------------------------------------

    private fun pressEnter() {
        val action = action
        if (action == null) sendDownUpKeyEvents(KeyEvent.KEYCODE_ENTER) else currentInputConnection?.performEditorAction(action)
    }

    /** Apps delete the selection or a character on this key, but some take an accent or an emoji apart. */
    private fun delete() {
        val ic = currentInputConnection ?: return
        // Passwords aren't read.
        val length = if (password || !ic.getSelectedText(0).isNullOrEmpty()) 1 else lastCharacter(ic.getTextBeforeCursor(32, 0) ?: "")
        if (length > 1) ic.deleteSurroundingText(length, 0) else sendDownUpKeyEvents(KeyEvent.KEYCODE_DEL)
    }

    /** At the end of the text this key would leave the field, so look for some [ahead]. */
    private fun move(key: Int, ahead: InputConnection.() -> CharSequence?) {
        val ic = currentInputConnection ?: return
        if (password || !ic.ahead().isNullOrEmpty()) sendDownUpKeyEvents(key)
    }

    private fun switchKeyboard() {
        if (Build.VERSION.SDK_INT >= 28 && switchToPreviousInputMethod()) return
        getSystemService(InputMethodManager::class.java).showInputMethodPicker()
    }

    private companion object {
        const val COPIED_MS = 60_000L
        const val SETTLE_MS = 1000L
    }
}
