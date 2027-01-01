package dev.dvjn.ears

import android.graphics.Color
import android.inputmethodservice.InputMethodService
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import kotlin.concurrent.thread

/** The voice keyboard: types what is said while it is open into the field, as one text at the end. */
class KeyboardService : InputMethodService(), Dictator.Listener {
    private val main = Handler(Looper.getMainLooper())
    private lateinit var prefs: Prefs
    private lateinit var dictator: Dictator

    private var statusView: TextView? = null
    private var levelView: LevelView? = null
    private var micButton: Button? = null

    /** Counts the fields that were selected, so text never goes to another one than it was meant for. */
    private var field = 0

    /** The field the running dictation is for. */
    private var target = 0

    /** What to tell the user about the last dictation. */
    private var status = ""
    private var copiedAt = 0L

    override fun onCreate() {
        super.onCreate()
        prefs = Prefs(this)
        dictator = Dictator(this, this)
    }

    @Suppress("DEPRECATION") // Android 15 and later no longer need these, older ones do.
    override fun onCreateInputView(): View {
        val p = Palette(this)
        fun key(icon: Int, label: String, onClick: () -> Unit) =
            iconButton(icon, label, p.raised, p.text, onClick = onClick)
                .apply { background = pressable(rounded(p.raised, 8), p.text) }
        val switch = key(R.drawable.ic_keyboard, "Switch keyboard", ::switchKeyboard)

        val status = TailTextView(this, 3).apply {
            setTextColor(p.dim)
            textSize = 15f
            gravity = Gravity.CENTER_HORIZONTAL
            minLines = 2
        }
        val level = LevelView(this, p.rec, p.raised)
        val mic = Button(this).apply {
            textSize = 17f
            isAllCaps = false
            stateListAnimator = null
            setOnClickListener { onMic() }
        }
        val keys = LinearLayout(this).apply {
            fun add(view: View, weight: Float) =
                addView(view, LinearLayout.LayoutParams(0, px(48), weight).apply { setMargins(px(3), 0, px(3), 0) })
            add(switch, 1f)
            add(key(R.drawable.ic_space, "Space") { currentInputConnection?.commitText(" ", 1) }, 2f)
            add(key(R.drawable.ic_backspace, "Delete") { sendDownUpKeyEvents(KeyEvent.KEYCODE_DEL) }, 1f)
            add(key(R.drawable.ic_return, "Enter", ::pressEnter), 1f)
        }

        // The background goes on behind the navigation bar, as Android 15 and later always have it.
        if (Build.VERSION.SDK_INT >= 30) window.window?.run {
            setDecorFitsSystemWindows(false)
            isNavigationBarContrastEnforced = false
            navigationBarColor = Color.TRANSPARENT
            attributes = attributes.apply {
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            }
            val light = WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
            insetsController?.setSystemBarsAppearance(if (p.dark) 0 else light, light)
        }

        statusView = status
        levelView = level
        micButton = mic
        render()

        return LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(p.surface)
            setPadding(px(10), px(10), px(10), px(10))
            addView(status, LinearLayout.LayoutParams(-1, -2))
            addView(level, LinearLayout.LayoutParams(-1, px(6)).apply { setMargins(px(3), px(8), px(3), px(10)) })
            addView(mic, LinearLayout.LayoutParams(-1, px(56)).apply { setMargins(px(3), 0, px(3), px(8)) })
            addView(keys, LinearLayout.LayoutParams(-1, -2))
            if (Build.VERSION.SDK_INT >= 30) {
                setOnApplyWindowInsetsListener { v, insets ->
                    val types = WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout()
                    val bars = insets.getInsets(types or WindowInsets.Type.tappableElement())
                    // With gesture navigation Android draws its own buttons to hide and
                    // switch keyboards down there, and calls that a caption bar. Not
                    // every version says so, but they are always 48 dp high.
                    val bottom = if (bars.bottom > 0) maxOf(bars.bottom, px(48)) else 0
                    switch.visibility =
                        if (insets.getInsets(WindowInsets.Type.captionBar()).bottom > 0) View.GONE else View.VISIBLE
                    v.setPadding(px(10) + bars.left, px(10), px(10) + bars.right, px(10) + bottom)
                    // Insets arrive during a layout, which would miss the new height.
                    v.post(v::requestLayout)
                    insets
                }
            }
        }
    }

    // The extracted-text UI would hide the field in landscape.
    override fun onEvaluateFullscreenMode() = false

    override fun onStartInput(attribute: EditorInfo, restarting: Boolean) {
        super.onStartInput(attribute, restarting)
        if (!restarting) field++
    }

    override fun onFinishInput() {
        field++
        super.onFinishInput()
    }

    override fun onStartInputView(info: EditorInfo, restarting: Boolean) {
        super.onStartInputView(info, restarting)
        if (!restarting && dictator.state == Dictator.State.Idle) {
            // A text may have been copied after the keyboard closed: say so now.
            if (SystemClock.elapsedRealtime() - copiedAt > COPIED_MS) status = ""
            val ready = dictator.micAllowed() && prefs.source() != null
            if (status.isEmpty() && prefs.autoStart && ready && takesWords(info.inputType)) start()
        }
        render()
    }

    /** The user closed the keyboard or went elsewhere: what was said so far is kept. */
    override fun onFinishInputView(finishingInput: Boolean) {
        dictator.stop()
        super.onFinishInputView(finishingInput)
    }

    override fun onDestroy() {
        dictator.close()
        super.onDestroy()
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
        render()
    }

    // The live preview stays out of the field: Android would leave half a text
    // behind in there when the user goes elsewhere.
    override fun onChanged() = render()

    override fun onLevel(level: Float) {
        levelView?.show(level)
    }

    override fun onDone(text: String?, note: String?) {
        val ic = connection()
        if (text == null) return tell(if (ic == null) "" else note ?: "")
        if (ic == null) return copy(text, listOfNotNull(note, FIELD_CHANGED).joinToString(". "))
        ic.commitText(spaced(text, ic.getTextBeforeCursor(1, 0)), 1)
        tell(note ?: "")
        // Reading it back waits for the other app.
        thread(name = "ears-insert") {
            if (arrived(text) { ic.getTextBeforeCursor(text.length, 0) }) return@thread
            main.post { copy(text, NOT_TAKEN) }
        }
    }

    private fun copy(text: String, why: String) {
        copyText(text)
        copiedAt = SystemClock.elapsedRealtime()
        tell(why)
        // Android 13 and later hide this, but show that something was copied.
        if (!isInputViewShown) Toast.makeText(this, why, Toast.LENGTH_LONG).show()
    }

    private fun tell(text: String) {
        status = text
        render()
    }

    /** The field the dictation is for, while it is still the selected one. */
    private fun connection() = currentInputConnection?.takeIf {
        field == target && !isPassword(currentInputEditorInfo?.inputType ?: 0)
    }

    private fun render() {
        val mic = micButton ?: return
        val p = Palette(this)
        fun show(label: String, color: Int, ink: Int, enabled: Boolean = true) {
            mic.text = label
            mic.isEnabled = enabled
            mic.setTextColor(ink)
            mic.background = pressable(rounded(color, 12), ink)
        }
        mic.keepScreenOn = dictator.state != Dictator.State.Idle
        statusView?.text = when {
            dictator.state == Dictator.State.Listening -> dictator.preview.ifEmpty { dictator.hint }
            dictator.state == Dictator.State.Working -> dictator.preview
            else -> status
        }
        when (dictator.state) {
            Dictator.State.Listening -> show("Stop", p.rec, p.recInk)
            Dictator.State.Working -> show("Transcribing…", p.raised, p.dim, enabled = false)
            Dictator.State.Idle ->
                if (isPassword(currentInputEditorInfo?.inputType ?: 0)) {
                    show("Not used in password fields", Color.TRANSPARENT, p.dim, enabled = false)
                } else {
                    show("Dictate", p.accent, p.accentInk)
                }
        }
        if (dictator.state != Dictator.State.Listening) levelView?.show(0f)
    }

    // ---- Keys --------------------------------------------------------------

    private fun pressEnter() {
        val info = currentInputEditorInfo
        val action = info?.imeOptions?.and(EditorInfo.IME_MASK_ACTION) ?: EditorInfo.IME_ACTION_NONE
        val plain = info == null ||
            info.imeOptions and EditorInfo.IME_FLAG_NO_ENTER_ACTION != 0 ||
            action == EditorInfo.IME_ACTION_NONE ||
            action == EditorInfo.IME_ACTION_UNSPECIFIED
        if (plain) sendDownUpKeyEvents(KeyEvent.KEYCODE_ENTER) else currentInputConnection?.performEditorAction(action)
    }

    private fun switchKeyboard() {
        if (Build.VERSION.SDK_INT >= 28 && switchToPreviousInputMethod()) return
        getSystemService(InputMethodManager::class.java).showInputMethodPicker()
    }

    private companion object {
        const val COPIED_MS = 60_000L
    }
}
