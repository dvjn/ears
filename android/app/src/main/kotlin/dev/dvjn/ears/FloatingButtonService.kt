package dev.dvjn.ears

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.InputMethod
import android.animation.TimeInterpolator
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
import android.graphics.Region
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.view.Gravity
import android.view.MotionEvent
import android.view.VelocityTracker
import android.view.View
import android.view.ViewConfiguration
import android.view.WindowInsets
import android.view.WindowManager
import android.view.WindowManager.LayoutParams
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityWindowInfo
import android.view.inputmethod.EditorInfo
import android.view.animation.DecelerateInterpolator
import android.view.animation.PathInterpolator
import android.widget.FrameLayout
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
    private val leave = Runnable { dictator.stop("Stopped when you left the app") }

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
            dictator.stop("Stopped when the screen turned off")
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
            overlay.remove()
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
        overlay.remove()
        overlay = Overlay()
        update()
    }

    // ---- When to show ------------------------------------------------------

    private fun update() {
        if (!::overlay.isInitialized || closed) return
        val type = editor?.inputType
        val hidden = (type != null && isPassword(type)) ||
            getSystemService(KeyguardManager::class.java).isKeyguardLocked
        if (hidden) dictator.stop("Stopped at a password or the lock screen")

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
        if (!dictator.micAllowed()) return open(MainActivity::class.java, MainActivity.ALLOW_MIC)
        if (prefs.source() == null) return open(SettingsActivity::class.java)
        target = field
        targetApp = editor?.packageName
        main.removeCallbacks(leave)
        main.removeCallbacks(dropNotice)
        notice = null
        dictator.start()?.let(::tell)
    }

    override fun onChanged() {
        update()
        overlay.level(dictator.level)
    }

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

    /**
     * A window over the whole screen that takes touches only where the button or
     * the panel is. These move inside it, which is smooth; moving a window is not.
     */
    private inner class Overlay {
        private val p = Palette(this@FloatingButtonService)
        private val screen = windowManager.currentWindowMetrics
        private val height = screen.bounds.height()
        private val edges = screen.windowInsets
            .getInsetsIgnoringVisibility(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
        private val size = px(56)
        private val margin = px(8)

        /** How far the button is above the keyboard: at first, clear of the message box that is usually there. */
        private var offset = prefs.buttonOffset ?: px(72)
        private var keyboard = height * 3 / 5
        private var shown: View? = null
        private var added = false
        private var dragging = false

        private val button = iconButton(R.drawable.ic_mic, "Dictate", p.accent, p.accentInk, onClick = ::start).apply {
            elevation = px(6).toFloat()
            setOnTouchListener(Drag())
        }

        private val text = TailTextView(this@FloatingButtonService, 3).apply {
            minLines = 2
            gravity = Gravity.CENTER_VERTICAL
            textSize = 15f
            setTextColor(p.text)
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        private val meter = LevelView(this@FloatingButtonService, p.rec, p.raised)
        private val cancel = iconButton(R.drawable.ic_close, "Cancel", p.raised, p.text) {
            main.removeCallbacks(dropNotice)
            notice = null
            dictator.cancel()
            update()
        }
        private val stop = iconButton(R.drawable.ic_stop, "Stop", p.rec, p.recInk) { dictator.stop() }
        private val panel = LinearLayout(this@FloatingButtonService).apply {
            gravity = Gravity.CENTER_VERTICAL
            background = rounded(p.surface, 16, p.line)
            elevation = px(6).toFloat()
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
                addView(view, LinearLayout.LayoutParams(px(48), px(48)).apply { marginStart = px(8) })
            }
        }

        private val holder = FrameLayout(this@FloatingButtonService).apply {
            clipChildren = false
            addView(button, FrameLayout.LayoutParams(size, size, Gravity.BOTTOM or Gravity.END))
            addView(panel, FrameLayout.LayoutParams(-1, -2, Gravity.BOTTOM))
            for (view in listOf(button, panel)) {
                view.alpha = 0f
                view.visibility = View.INVISIBLE
            }
        }
        private val root = FrameLayout(this@FloatingButtonService).apply {
            clipChildren = false
            val width = minOf(screen.bounds.width() - edges.left - edges.right - 2 * margin, px(460))
            addView(
                holder,
                FrameLayout.LayoutParams(width, -2, Gravity.BOTTOM or Gravity.END).apply { marginEnd = edges.right + margin },
            )
            addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> takeTouches() }
        }

        fun show(keyboard: Int?) {
            val state = dictator.state
            if (state != Dictator.State.Idle || notice != null) {
                val now = when (state) {
                    Dictator.State.Listening -> dictator.preview.ifEmpty { dictator.hint }
                    Dictator.State.Working -> "Transcribing…"
                    Dictator.State.Idle -> notice
                }
                if (text.text.toString() != now) text.text = now
                stop.visibility = if (state == Dictator.State.Listening) View.VISIBLE else View.GONE
                meter.visibility = if (state == Dictator.State.Listening) View.VISIBLE else View.INVISIBLE
                swap(panel)
            } else {
                swap(button)
            }
            root.keepScreenOn = state != Dictator.State.Idle

            // It keeps its place when the keyboard closes under a dictation.
            val moved = keyboard != null && keyboard != this.keyboard
            if (keyboard != null) this.keyboard = keyboard
            if (!added) {
                added = true
                root.alpha = 0f
                holder.translationY = place()
                windowManager.addView(root, window())
            } else if (moved && !dragging) {
                move(EASE, MOVE_MS)
            }
            root.animate().alpha(1f).setDuration(FADE_MS)
        }

        fun hide() {
            if (added) root.animate().alpha(0f).setDuration(FADE_MS).withEndAction(::remove)
        }

        /** Hide at once. */
        fun remove() {
            root.animate().cancel()
            if (added) windowManager.removeViewImmediate(root)
            added = false
        }

        fun level(level: Float) = meter.show(level)

        private fun swap(view: View) {
            val old = shown
            if (old === view) return
            shown = view
            old?.animate()?.alpha(0f)?.setDuration(FADE_MS)?.withEndAction { old.visibility = View.INVISIBLE }
            meter.show(0f)
            view.animate().cancel()
            view.visibility = View.VISIBLE
            view.animate().alpha(1f).setDuration(FADE_MS)
            takeTouches()
        }

        /** Where the bottom of the button and the panel belongs, from the bottom of the screen. */
        private fun place() = (keyboard - offset.coerceIn(0, room()) - height).toFloat()

        /** How far up the button can go: below the status bar and a cutout. */
        private fun room() = (keyboard - size - edges.top - margin).coerceAtLeast(0)

        private fun move(how: TimeInterpolator, ms: Long) {
            holder.animate().translationY(place()).setInterpolator(how).setDuration(ms)
            takeTouches()
        }

        /** Everything around the button belongs to the app and the keyboard below. */
        private fun takeTouches() {
            val view = shown ?: return
            val area = Rect(view.left, view.top, view.right, view.bottom)
            area.offset(holder.left, holder.top + place().toInt())
            root.rootSurfaceControl?.setTouchableRegion(Region(area))
        }

        private fun window() = LayoutParams(
            LayoutParams.MATCH_PARENT,
            LayoutParams.MATCH_PARENT,
            LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            // Never takes the focus, so the field and the keyboard keep it.
            LayoutParams.FLAG_NOT_FOCUSABLE or LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            layoutInDisplayCutoutMode = LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            setFitInsetsTypes(0)
            title = "ears"
        }

        /** Moves the button up and down, out of the way of what it covers. */
        private inner class Drag : View.OnTouchListener {
            private val slop = ViewConfiguration.get(this@FloatingButtonService).scaledTouchSlop
            private val speed = VelocityTracker.obtain()
            private var from = 0f
            private var was = 0

            @SuppressLint("ClickableViewAccessibility") // Taps still go to the button's click listener.
            override fun onTouch(view: View, event: MotionEvent): Boolean {
                // On the screen, as the button itself moves.
                val finger = event.rawY
                if (event.actionMasked == MotionEvent.ACTION_DOWN) speed.clear()
                MotionEvent.obtain(event).run {
                    setLocation(event.rawX, finger)
                    speed.addMovement(this)
                    recycle()
                }
                when (event.actionMasked) {
                    MotionEvent.ACTION_DOWN -> {
                        from = finger
                        was = offset.coerceIn(0, room())
                    }
                    MotionEvent.ACTION_MOVE -> {
                        if (!dragging && abs(from - finger) > slop) {
                            dragging = true
                            view.isPressed = false
                            from += if (finger > from) slop else -slop
                            holder.animate().cancel()
                        }
                        if (dragging) {
                            offset = (was + (from - finger).toInt()).coerceIn(0, room())
                            holder.translationY = place()
                        }
                    }
                    MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> if (dragging) {
                        // It slows down from the finger's speed.
                        speed.computeCurrentVelocity(1000)
                        offset = (offset - speed.yVelocity * FLING_MS / 2000).toInt().coerceIn(0, room())
                        prefs.buttonOffset = offset
                        move(DecelerateInterpolator(), FLING_MS)
                        dragging = false
                        return true
                    }
                }
                return dragging
            }
        }
    }

    private companion object {
        const val NOTICE_MS = 5000L
        const val LEAVE_MS = 1500L
        const val FADE_MS = 150L
        const val MOVE_MS = 250L
        const val FLING_MS = 250L
        val EASE = PathInterpolator(0.2f, 0f, 0f, 1f)
    }
}
