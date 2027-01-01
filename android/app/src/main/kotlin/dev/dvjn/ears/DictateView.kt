package dev.dvjn.ears

import android.annotation.SuppressLint
import android.app.Activity
import android.content.Context
import android.view.Gravity
import android.view.View
import android.widget.ImageButton
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView

/** The app's own dictation. Android may rebuild or close the window meanwhile, and the text must not go with it. */
class AppDictation private constructor(context: Context) : Dictator.Listener {
    val dictator = Dictator(context, this)
    private val prefs = Prefs(context)

    /** The window that shows it. */
    var view: Dictator.Listener? = null
    var problem: String? = null

    override fun onChanged() {
        // Kept in case the app is ended before the final text is there.
        if (dictator.state == Dictator.State.Working) dictator.preview.ifEmpty { null }?.let { prefs.lastText = it }
        view?.onChanged()
    }

    override fun onLevel(level: Float) {
        view?.onLevel(level)
    }

    override fun onDone(text: String?, note: String?) {
        if (text != null) prefs.lastText = text
        problem = note
        view?.onDone(text, note)
    }

    companion object {
        @SuppressLint("StaticFieldLeak") // Holds the application, which lives as long.
        private var only: AppDictation? = null

        fun get(context: Context) = only ?: AppDictation(context.applicationContext).also { only = it }
    }
}

/** Dictating in the app: tap, speak, copy the text. */
@SuppressLint("ViewConstructor")
class DictateView(
    private val activity: Activity,
    private val p: Palette,
    private val askForMic: () -> Unit,
    private val openSettings: () -> Unit,
) : LinearLayout(activity), Dictator.Listener {
    private val dictation = AppDictation.get(activity)
    private val dictator = dictation.dictator
    private val prefs = Prefs(activity)
    private var copied = false

    private val heading = activity.label("", 13f, p.dim)
    private val body = activity.label("", 18f, p.text).apply { setTextIsSelectable(true) }
    private val scroll = ScrollView(activity).apply {
        setPadding(activity.px(16), activity.px(14), activity.px(16), activity.px(14))
        addView(body)
    }
    private val copy = activity.button("Copy", p) {
        activity.copyText(prefs.lastText)
        copied = true
        render()
    }
    private val status = activity.label("", 15f, p.dim).apply {
        gravity = Gravity.CENTER
        accessibilityLiveRegion = ACCESSIBILITY_LIVE_REGION_POLITE
    }
    private val meter = LevelView(activity, p.rec, p.raised)
    private val mic: ImageButton = activity.iconButton(R.drawable.ic_mic, "Dictate", p.accent, p.accentInk, large = true, ::onMic)
        .apply { activity.px(22).let { setPadding(it, it, it, it) } }

    init {
        orientation = VERTICAL
        gravity = Gravity.CENTER_HORIZONTAL
        setPadding(activity.px(16), activity.px(8), activity.px(16), activity.px(24))
        addView(
            LinearLayout(activity).apply {
                orientation = VERTICAL
                background = activity.rounded(p.surface, 14, p.line)
                addView(
                    LinearLayout(activity).apply {
                        gravity = Gravity.CENTER_VERTICAL
                        minimumHeight = activity.px(56)
                        setPadding(activity.px(16), activity.px(6), activity.px(8), 0)
                        addView(heading, LayoutParams(0, -2, 1f))
                        addView(copy, LayoutParams(-2, activity.px(44)))
                    },
                )
                addView(scroll, LayoutParams(-1, 0, 1f))
            },
            LayoutParams(-1, 0, 1f),
        )
        addView(status, LayoutParams(-1, -2).apply { topMargin = activity.px(20) })
        addView(
            meter,
            LayoutParams(activity.px(160), activity.px(6)).apply {
                topMargin = activity.px(12)
                bottomMargin = activity.px(16)
            },
        )
        addView(mic, LayoutParams(activity.px(84), activity.px(84)))
        dictation.view = this
        render()
    }

    fun stop() = dictator.stop()

    /** The window is gone; a running dictation still keeps its text. */
    fun detach() {
        if (dictation.view === this) dictation.view = null
    }

    private fun onMic() {
        when (dictator.state) {
            Dictator.State.Listening -> dictator.stop()
            Dictator.State.Working -> {}
            Dictator.State.Idle -> when {
                prefs.source() == null -> openSettings()
                !dictator.micAllowed() -> askForMic()
                else -> {
                    copied = false
                    dictation.problem = dictator.start()
                    render()
                }
            }
        }
    }

    override fun onChanged() {
        render()
        scroll.post { scroll.fullScroll(FOCUS_DOWN) }
    }

    override fun onLevel(level: Float) = meter.show(level)

    override fun onDone(text: String?, note: String?) = render()

    private fun render() {
        val state = dictator.state
        val idle = state == Dictator.State.Idle
        val text = prefs.lastText
        val problem = dictation.problem
        keepScreenOn = !idle

        heading.text = if (idle) "Last transcription" else "Live"
        val shown = if (idle) text else dictator.preview
        body.text = shown.ifEmpty {
            when (state) {
                Dictator.State.Idle -> "Nothing transcribed yet."
                Dictator.State.Listening -> dictator.hint
                Dictator.State.Working -> "Finishing…"
            }
        }
        body.setTextColor(if (shown.isEmpty()) p.dim else p.text)
        copy.visibility = if (idle && text.isNotEmpty()) View.VISIBLE else View.GONE
        copy.text = if (copied) "Copied" else "Copy"

        status.text = when (state) {
            Dictator.State.Idle -> problem ?: "Ready"
            Dictator.State.Listening -> "Tap to stop"
            Dictator.State.Working -> "Transcribing…"
        }
        status.setTextColor(if (idle && problem != null) p.err else p.dim)
        meter.visibility = if (state == Dictator.State.Listening) View.VISIBLE else View.INVISIBLE
        if (state != Dictator.State.Listening) meter.show(0f)

        if (state == Dictator.State.Listening) {
            mic.show(R.drawable.ic_stop, "Stop", p.rec, p.recInk)
        } else {
            mic.show(R.drawable.ic_mic, "Dictate", p.accent, p.accentInk)
        }
        mic.isEnabled = state != Dictator.State.Working
        mic.alpha = if (mic.isEnabled) 1f else 0.5f
    }
}
