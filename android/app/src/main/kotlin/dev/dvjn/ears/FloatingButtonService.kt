package dev.dvjn.ears

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.InputMethod
import android.annotation.TargetApi
import android.app.KeyguardManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.graphics.PixelFormat
import android.graphics.Rect
import android.graphics.Region
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.view.View
import android.view.WindowInsets.Type
import android.view.WindowManager
import android.view.WindowManager.LayoutParams
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityManager
import android.view.accessibility.AccessibilityWindowInfo
import android.view.inputmethod.EditorInfo
import android.widget.Toast
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.SizeTransform
import androidx.compose.animation.core.MutableTransitionState
import androidx.compose.animation.core.animateIntAsState
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.FloatingActionButton
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.toAndroidRect
import androidx.compose.ui.keepScreenOn
import androidx.compose.ui.layout.onLayoutRectChanged
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import kotlin.concurrent.thread
import kotlin.math.roundToInt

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
    private val host = ComposeHost()

    /** The window with the button, while there is one, and whether that is to be seen or to fade away. */
    private var overlay: View? = null
    private lateinit var shown: MutableTransitionState<Boolean>

    /** The top of the keyboard, from the top of the screen. The button keeps its place when it closes. */
    private var keyboard by mutableIntStateOf(0)

    /** How far the button is above the keyboard. */
    private var offset by mutableFloatStateOf(0f)

    /** The selected text field, as its app describes it to a keyboard. */
    private var editor: EditorInfo? = null

    /** Counts the fields that were selected, so text never goes to another one than it was meant for. */
    private var field = 0

    /** The field the running dictation is for. */
    private var target = 0
    private val leave = Runnable { dictator.stop("Stopped when the text field changed") }

    /** Android has turned the service off. */
    private var closed = false

    /** Something to tell the user about the last dictation. */
    private var notice by mutableStateOf<String?>(null)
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
        // At first, clear of the message box that is usually right above the keyboard.
        offset = prefs.buttonOffset?.toFloat() ?: (72 * resources.displayMetrics.density)
        registerReceiver(screenOff, IntentFilter(Intent.ACTION_SCREEN_OFF), RECEIVER_NOT_EXPORTED)
        update()
    }

    override fun onUnbind(intent: Intent?): Boolean {
        if (::dictator.isInitialized) {
            unregisterReceiver(screenOff)
            main.removeCallbacks(dropNotice)
            main.removeCallbacks(leave)
            closed = true
            overlay?.let(windowManager::removeViewImmediate)
            host.close()
            dictator.close()
        }
        return false
    }

    override fun onCreateInputMethod() = object : InputMethod(this) {
        // Nothing tells a restart of the same field from a move to another one in
        // a web page or a Compose app.
        override fun onStartInput(attribute: EditorInfo, restarting: Boolean) = onField(attribute)

        override fun onFinishInput() = onField(null)
    }

    private fun onField(now: EditorInfo?) {
        editor = now
        field++
        // Listening ends soon after, as the user may still be in the middle of a word.
        main.removeCallbacks(leave)
        main.postDelayed(leave, LEAVE_MS)
        update()
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent) = update()

    override fun onInterrupt() {}

    // ---- When to show ------------------------------------------------------

    private fun update() {
        if (!::dictator.isInitialized || closed) return
        val type = editor?.inputType
        val hidden = (type != null && isPassword(type)) ||
            getSystemService(KeyguardManager::class.java).isKeyguardLocked
        if (hidden) dictator.stop("Stopped at a password or the lock screen")

        val keyboard = keyboardTop()
        val offered = keyboard != null && type != null && takesWords(type) && !earsKeyboard()
        if (!hidden && (offered || dictator.state != Dictator.State.Idle || notice != null)) {
            if (keyboard != null) this.keyboard = keyboard
            if (overlay == null) addOverlay()
            shown.targetState = true
            // It counts from when it can be read, which is later after the lock screen.
            if (notice != null && !main.hasCallbacks(dropNotice)) {
                val time = getSystemService(AccessibilityManager::class.java)
                    .getRecommendedTimeoutMillis(NOTICE_MS, AccessibilityManager.FLAG_CONTENT_TEXT)
                main.postDelayed(dropNotice, time.toLong())
            }
        } else if (overlay != null) {
            shown.targetState = false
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
        main.removeCallbacks(leave)
        main.removeCallbacks(dropNotice)
        notice = null
        dictator.start()?.let(::tell)
    }

    override fun onChanged() = update()

    override fun onDone(text: String?, note: String?) {
        tell(note)
        if (text != null) insert(text, note)
    }

    override fun onFailed(why: String) =
        if (closed) Toast.makeText(this, why, Toast.LENGTH_LONG).show() else tell(why)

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
                tell(listOfNotNull(note, NOT_TAKEN).joinToString(". "))
            }
        }
    }

    // ---- The button and the panel ------------------------------------------

    /**
     * A window over the whole screen that takes touches only where the button or
     * the panel is. These move inside it, which is smooth; moving a window is not.
     */
    private fun addOverlay() {
        shown = MutableTransitionState(false)
        val view = ComposeView(this)
        host.attach(view)
        view.setContent { EarsTheme { Overlay() } }
        val window = LayoutParams(
            LayoutParams.MATCH_PARENT,
            LayoutParams.MATCH_PARENT,
            LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            // Never takes the focus, so the field and the keyboard keep it.
            LayoutParams.FLAG_NOT_FOCUSABLE or LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        )
        window.layoutInDisplayCutoutMode = LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
        window.setFitInsetsTypes(0)
        window.title = "ears"
        windowManager.addView(view, window)
        overlay = view
    }

    @Composable
    private fun Overlay() {
        val view = LocalView.current
        val screen = remember(LocalConfiguration.current) { windowManager.currentWindowMetrics }
        val edges = screen.windowInsets.getInsetsIgnoringVisibility(Type.systemBars() or Type.displayCutout())
        // The button ends below the status bar and a cutout.
        val top = edges.top + with(LocalDensity.current) { (MARGIN + 56.dp).toPx() }
        val keyboard by animateIntAsState(minOf(keyboard, screen.bounds.height()))
        fun height() = offset.coerceIn(0f, maxOf(keyboard - top, 0f))

        // Nothing takes touches until it has its place.
        DisposableEffect(Unit) {
            view.rootSurfaceControl?.setTouchableRegion(Region())
            onDispose {}
        }
        if (shown.isIdle && !shown.currentState) {
            LaunchedEffect(Unit) {
                // It may be wanted again by now.
                if (shown.targetState) return@LaunchedEffect
                windowManager.removeView(view.rootView)
                overlay = null
            }
        }
        Box(
            Modifier
                .fillMaxSize()
                .windowInsetsPadding(WindowInsets(left = edges.left, right = edges.right))
                .padding(horizontal = MARGIN),
            contentAlignment = Alignment.BottomEnd,
        ) {
            AnimatedVisibility(
                shown,
                Modifier
                    .offset { IntOffset(0, (keyboard - height()).roundToInt() - screen.bounds.height()) }
                    // Everything around it belongs to the app and the keyboard below.
                    .onLayoutRectChanged(throttleMillis = 0, debounceMillis = SETTLE_MS) {
                        view.rootSurfaceControl?.setTouchableRegion(Region(it.boundsInRoot.toAndroidRect()))
                    },
                enter = fadeIn(),
                exit = fadeOut(),
            ) {
                AnimatedContent(
                    targetState = dictator.state != Dictator.State.Idle || notice != null,
                    transitionSpec = { fadeIn() togetherWith fadeOut() using SizeTransform(clip = false) },
                    contentAlignment = Alignment.BottomEnd,
                ) { busy ->
                    if (busy) {
                        Panel()
                    } else {
                        FloatingActionButton(
                            ::start,
                            Modifier.draggable(
                                rememberDraggableState { offset = height() - it },
                                Orientation.Vertical,
                                onDragStopped = { prefs.buttonOffset = height().roundToInt() },
                            ),
                        ) { Symbol(R.drawable.ic_mic, "Dictate") }
                    }
                }
            }
        }
    }

    @Composable
    private fun Panel() {
        val colors = MaterialTheme.colorScheme
        val state = dictator.state
        Surface(
            Modifier.widthIn(max = 460.dp).fillMaxWidth(),
            shape = MaterialTheme.shapes.large,
            color = colors.surfaceContainerHigh,
            shadowElevation = 6.dp,
        ) {
            Row(Modifier.padding(16.dp, 8.dp, 8.dp, 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    TailText(
                        when (state) {
                            Dictator.State.Listening -> dictator.preview.ifEmpty { dictator.hint }
                            Dictator.State.Working -> dictator.hint
                            Dictator.State.Idle -> notice ?: ""
                        },
                        news = state != Dictator.State.Listening,
                    )
                    if (state == Dictator.State.Listening) Level({ dictator.level }, Modifier.fillMaxWidth())
                }
                if (state != Dictator.State.Idle) Spacer(Modifier.keepScreenOn())
                IconButton(::cancel) { Symbol(R.drawable.ic_close, "Cancel") }
                if (state == Dictator.State.Listening) {
                    FilledIconButton(
                        { dictator.stop() },
                        colors = IconButtonDefaults.filledIconButtonColors(colors.error, colors.onError),
                    ) { Symbol(R.drawable.ic_stop, "Stop") }
                }
            }
        }
    }

    private fun cancel() {
        dictator.cancel()
        tell(null)
    }

    private companion object {
        val MARGIN = 8.dp
        const val NOTICE_MS = 5000
        const val LEAVE_MS = 1500L
        const val SETTLE_MS = 100L
    }
}
