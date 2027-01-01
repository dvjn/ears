package dev.dvjn.ears

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.InputMethod
import android.annotation.SuppressLint
import android.annotation.TargetApi
import android.app.KeyguardManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.res.Configuration
import android.graphics.PixelFormat
import android.graphics.Rect
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.WindowManager
import android.view.WindowManager.LayoutParams
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityWindowInfo
import android.view.inputmethod.EditorInfo
import android.widget.ImageButton
import android.widget.LinearLayout
import kotlin.concurrent.thread
import kotlin.math.abs

/**
 * A button over the keyboard, whichever that is, to dictate into the selected
 * text field of any app. Tapping it listens, tapping again inserts the text at
 * the cursor, and the keyboard stays open throughout.
 *
 * It is an accessibility service because only those may insert text next to
 * another keyboard and show a window over other apps without a permission of
 * its own. Android also lets them use the microphone while another app is in
 * front. It learns the type of the selected field and the place of the
 * keyboard. Only when it inserts, it reads the text right around the cursor and
 * what is selected, and it keeps none of it.
 */
@TargetApi(Build.VERSION_CODES.TIRAMISU)
class FloatingButtonService : AccessibilityService(), Dictator.Listener {
    private val main = Handler(Looper.getMainLooper())
    private lateinit var prefs: Prefs
    private lateinit var dictator: Dictator
    private lateinit var windowManager: WindowManager
    private lateinit var overlay: Overlay

    /** The selected text field, as its app describes it to a keyboard. */
    private var editor: EditorInfo? = null

    /** Counts the fields that were selected, so text never goes to another one than it was meant for. */
    private var field = 0

    /** The field the running dictation is for, and its app. */
    private var target = 0
    private var targetApp: String? = null
    private val leave = Runnable { dictator.stop() }

    /** Android has turned the service off. */
    private var closed = false

    /** Something to tell the user about the last dictation. */
    private var notice: String? = null
    private val dropNotice = Runnable {
        notice = null
        update()
    }

    private val screenOff = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            dictator.stop()
            update()
        }
    }

    override fun onServiceConnected() {
        prefs = Prefs(this)
        dictator = Dictator(this, this)
        windowManager = getSystemService(WindowManager::class.java)
        overlay = Overlay()
        registerReceiver(screenOff, IntentFilter(Intent.ACTION_SCREEN_OFF), RECEIVER_NOT_EXPORTED)
        update()
    }

    override fun onUnbind(intent: Intent?): Boolean {
        if (::dictator.isInitialized) {
            unregisterReceiver(screenOff)
            main.removeCallbacks(dropNotice)
            main.removeCallbacks(leave)
            closed = true
            overlay.hide()
            dictator.close()
        }
        return false
    }

    override fun onCreateInputMethod() = object : InputMethod(this) {
        override fun onStartInput(attribute: EditorInfo, restarting: Boolean) {
            onField(attribute, same = restarting)
        }

        override fun onFinishInput() = onField(null, same = false)
    }

    private fun onField(now: EditorInfo?, same: Boolean) {
        editor = now
        if (!same) {
            field++
            // Listening ends soon after the user has left the app, but not in
            // the moment between two fields.
            main.removeCallbacks(leave)
            if (now?.packageName != targetApp) main.postDelayed(leave, LEAVE_MS)
        }
        update()
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent) = update()

    override fun onInterrupt() {}

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        if (!::overlay.isInitialized || closed) return
        // New colors or a new screen size.
        overlay.hide()
        overlay = Overlay()
        update()
    }

    // ---- When to show ------------------------------------------------------

    private fun update() {
        if (!::overlay.isInitialized || closed) return
        val type = editor?.inputType
        val hidden = (type != null && isPassword(type)) ||
            getSystemService(KeyguardManager::class.java).isKeyguardLocked
        if (hidden) dictator.stop()

        val keyboard = keyboardTop()
        val offered = keyboard != null && type != null && takesWords(type) && !earsKeyboard()
        if (!hidden && (offered || dictator.state != Dictator.State.Idle || notice != null)) {
            overlay.show(keyboard)
            if (notice != null && !main.hasCallbacks(dropNotice)) main.postDelayed(dropNotice, NOTICE_MS)
        } else {
            overlay.hide()
        }
    }

    /** The top edge of the keyboard on the screen, or null while it is closed. */
    private fun keyboardTop(): Int? {
        val bounds = Rect()
        windows.find { it.type == AccessibilityWindowInfo.TYPE_INPUT_METHOD }?.getBoundsInScreen(bounds)
        return bounds.top.takeIf { !bounds.isEmpty }
    }

    /** The voice keyboard is in use, which has its own button. */
    private fun earsKeyboard() =
        Settings.Secure.getString(contentResolver, Settings.Secure.DEFAULT_INPUT_METHOD)
            ?.startsWith("$packageName/") == true

    // ---- Dictation ---------------------------------------------------------

    private fun start() {
        if (!dictator.micAllowed()) return openEars(MainActivity.ALLOW_MIC)
        if (prefs.source() == null) return openEars(MainActivity.SET_UP)
        target = field
        targetApp = editor?.packageName
        main.removeCallbacks(leave)
        main.removeCallbacks(dropNotice)
        notice = null
        dictator.start()?.let(::tell)
    }

    override fun onChanged() = update()

    override fun onLevel(level: Float) = overlay.level(level)

    override fun onDone(text: String?, note: String?) {
        tell(note)
        if (text != null) insert(text, note)
    }

    private fun tell(text: String?) {
        main.removeCallbacks(dropNotice)
        notice = text
        update()
    }

    /** Insert at the cursor or over the selection; if that doesn't work, copy. */
    private fun insert(text: String, note: String?) {
        val ic = inputMethod?.currentInputConnection?.takeIf {
            !closed && field == target && takesWords(editor?.inputType ?: 0)
        }
        if (ic == null) {
            copyText(text)
            return tell(listOfNotNull(note, FIELD_CHANGED).joinToString(". "))
        }
        // These calls wait for the other app.
        thread(name = "ears-insert") {
            val around = ic.getSurroundingText(1, 0, 0)
            val before = around?.text?.take(minOf(around.selectionStart, around.selectionEnd).coerceAtLeast(0))
            ic.commitText(spaced(text, before), 1, null)
            if (arrived(text) { ic.getSurroundingText(text.length, 0, 0)?.text }) return@thread
            main.post {
                copyText(text)
                tell(NOT_TAKEN)
            }
        }
    }

    // ---- The button and the panel ------------------------------------------

    private inner class Overlay {
        private val p = Palette(this@FloatingButtonService)
        private val screen = windowManager.currentWindowMetrics.bounds
        private val size = px(BUTTON)
        private val margin = px(8)
        // Clear of the message box that usually sits right above the keyboard.
        private var offset = prefs.buttonOffset ?: px(72)
        private var keyboard: Int? = null
        private var shown: View? = null

        private val button = iconButton(BUTTON, R.drawable.ic_mic, "Dictate", p.accent, p.accentInk, ::start).apply {
            elevation = px(3).toFloat()
            setOnTouchListener(Drag())
        }

        private val text = TailTextView(this@FloatingButtonService, 3).apply {
            textSize = 15f
            setTextColor(p.text)
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        private val meter = LevelView(this@FloatingButtonService, p.rec, p.raised)
        private val cancel = iconButton(44, R.drawable.ic_close, "Cancel", p.raised, p.text) {
            main.removeCallbacks(dropNotice)
            notice = null
            dictator.cancel()
            update()
        }
        private val stop: ImageButton = iconButton(44, R.drawable.ic_stop, "Stop", p.rec, p.recInk) { dictator.stop() }
        private val panel = LinearLayout(this@FloatingButtonService).apply {
            gravity = Gravity.CENTER_VERTICAL
            background = rounded(p.surface, 16, p.line)
            elevation = px(3).toFloat()
            setPadding(px(14), px(10), px(10), px(10))
            addView(
                LinearLayout(context).apply {
                    orientation = LinearLayout.VERTICAL
                    addView(text, LinearLayout.LayoutParams(-1, -2))
                    addView(meter, LinearLayout.LayoutParams(-1, px(4)).apply { topMargin = px(8) })
                },
                LinearLayout.LayoutParams(0, -2, 1f),
            )
            for (view in listOf(cancel, stop)) {
                addView(view, LinearLayout.LayoutParams(px(44), px(44)).apply { marginStart = px(8) })
            }
        }

        fun show(keyboard: Int?) {
            // Keep the place when the keyboard closes under a dictation.
            this.keyboard = keyboard ?: this.keyboard
            val state = dictator.state
            val view: View = if (state == Dictator.State.Idle && notice == null) button else panel
            if (view === panel) {
                text.text = when (state) {
                    Dictator.State.Listening -> dictator.preview.ifEmpty { dictator.hint }
                    Dictator.State.Working -> "Transcribing…"
                    Dictator.State.Idle -> notice
                }
                stop.visibility = if (state == Dictator.State.Listening) View.VISIBLE else View.GONE
                meter.visibility = stop.visibility
            }
            if (shown === view) {
                windowManager.updateViewLayout(view, params(view))
            } else {
                hide()
                meter.show(0f)
                windowManager.addView(view, params(view))
                shown = view
            }
        }

        fun hide() {
            shown?.let(windowManager::removeView)
            shown = null
        }

        fun level(level: Float) = meter.show(level)

        private fun params(view: View): LayoutParams {
            val width = if (view === button) size else minOf(screen.width() - 2 * margin, px(460))
            val awake = if (dictator.state == Dictator.State.Idle) 0 else LayoutParams.FLAG_KEEP_SCREEN_ON
            return LayoutParams(
                width,
                if (view === button) size else LayoutParams.WRAP_CONTENT,
                LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
                // Never takes the focus, so the field and the keyboard keep it.
                LayoutParams.FLAG_NOT_FOCUSABLE or LayoutParams.FLAG_LAYOUT_IN_SCREEN or awake,
                PixelFormat.TRANSLUCENT,
            ).apply {
                gravity = Gravity.BOTTOM or Gravity.END
                x = margin
                y = screen.height() - (keyboard ?: (screen.height() * 3 / 5)) + offset.coerceIn(0, room())
                setFitInsetsTypes(0)
                title = "ears"
            }
        }

        /** How far up the button can go without leaving the screen. */
        private fun room() = ((keyboard ?: screen.height()) - 2 * size).coerceAtLeast(0)

        /** Moves the button up and down, out of the way of what it covers. */
        private inner class Drag : View.OnTouchListener {
            private val slop = ViewConfiguration.get(this@FloatingButtonService).scaledTouchSlop
            private var from = 0f
            private var was = 0
            private var dragging = false

            @SuppressLint("ClickableViewAccessibility") // Taps still go to the button's click listener.
            override fun onTouch(view: View, event: MotionEvent): Boolean {
                when (event.actionMasked) {
                    MotionEvent.ACTION_DOWN -> {
                        from = event.rawY
                        was = offset.coerceIn(0, room())
                        dragging = false
                    }
                    MotionEvent.ACTION_MOVE -> {
                        val moved = from - event.rawY
                        if (!dragging && abs(moved) > slop) {
                            dragging = true
                            view.isPressed = false
                        }
                        if (dragging) {
                            offset = (was + moved.toInt()).coerceIn(0, room())
                            windowManager.updateViewLayout(view, params(view))
                        }
                    }
                    MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> if (dragging) prefs.buttonOffset = offset
                }
                return dragging
            }
        }
    }

    private companion object {
        /** The button's size, in dp. */
        const val BUTTON = 52
        const val NOTICE_MS = 5000L
        const val LEAVE_MS = 1500L
    }
}
