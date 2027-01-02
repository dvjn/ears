package dev.dvjn.ears

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioManager
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlin.math.log10
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.asExecutor
import uniffi.ears_ffi.Dictation
import uniffi.ears_ffi.DictationEvents
import uniffi.ears_ffi.Source
import uniffi.ears_ffi.Transcript

/**
 * Runs a dictation from the microphone to the finished text, for the app, the
 * keyboard and the floating button alike. Use it from the main thread; the
 * listener is called there too. What it shows is Compose state.
 */
class Dictator(private val context: Context, private val listener: Listener) {
    enum class State { Idle, Listening, Working }

    interface Listener {
        /** [state] or [preview] changed. */
        fun onChanged() {}

        /**
         * The dictation ended; [state] is Idle again. [text] is what was said,
         * as far as it is known; [note] is what to tell the user about it. Both
         * are null when there is a [failure] to show.
         */
        fun onDone(text: String?, note: String?)
    }

    var state by mutableStateOf(State.Idle)
        private set

    /** What has been heard so far. */
    val preview: String
        get() = listOf(committed, partial).filter { it.isNotBlank() }.joinToString(" ")

    /** What to show while there is no [preview]. */
    var hint by mutableStateOf("")
        private set

    /** How loud the microphone is, 0 to 1. */
    var level by mutableFloatStateOf(0f)
        private set

    /** Why the last dictation could not be transcribed, while it can be tried again. What was heard is in [preview]. */
    var failure by mutableStateOf<String?>(null)
        private set

    private val main = Handler(Looper.getMainLooper())
    private val audio = context.getSystemService(AudioManager::class.java)
    private val prefs = Prefs(context)

    private var run: Run? = null

    /** The one behind [failure], which holds the recording: in memory only. */
    private var failed: Run? = null
    private var closed = false
    private var committed by mutableStateOf("")
    private var partial by mutableStateOf("")

    /** Why the dictation stopped, when it wasn't the user. */
    private var reason: String? = null

    fun micAllowed() =
        context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    /** Start listening. Returns why it can't, or null when it does. */
    fun start(): String? {
        if (state != State.Idle) return null
        if (!micAllowed()) return "Allow the microphone in the ears app"
        val source = prefs.source() ?: return NOT_SET_UP
        val run = Run()
        val recorder = Recorder(SAMPLE_RATE, run::push) {
            main.post { if (this.run === run) stop("The microphone stopped working") }
        }
        if (!recorder.start()) return "Couldn't open the microphone"
        run.recorder = recorder
        discard()
        this.run = run
        committed = ""
        partial = ""
        reason = null
        level = 0f
        hint = "Starting the microphone…"
        state = State.Listening
        run.worker.execute {
            try {
                run.open(Dictation.start(source, SAMPLE_RATE.toUInt(), run))
            } catch (e: Exception) {
                Log.w(TAG, "starting the dictation failed: ${e.message}")
                main.post { if (this.run === run) fail(e.message ?: "couldn't start") }
            }
        }
        main.postDelayed(run.watcher, WATCH_MS)
        listener.onChanged()
        return null
    }

    /** Stop listening and turn what was said into text. [why] is for the user, if it wasn't them. */
    fun stop(why: String? = null) {
        val run = run ?: return
        if (state != State.Listening) return
        reason = why
        run.recorder?.stop()
        level = 0f
        hint = "Transcribing…"
        state = State.Working
        listener.onChanged()
        run.worker.execute {
            val result = run.finish() ?: return@execute
            main.post { if (this.run === run) end(result) }
        }
    }

    /** Transcribe the recording behind [failure] again, as the settings are now. */
    fun retry() {
        val run = failed ?: return
        val source = prefs.source() ?: return run { failure = NOT_SET_UP }
        failed = null
        failure = null
        reason = null
        this.run = run
        hint = "Transcribing…"
        state = State.Working
        listener.onChanged()
        run.worker.execute {
            val result = run.finish(source) ?: return@execute
            main.post { if (this.run === run) end(result) }
        }
    }

    /** Give up on the recording behind [failure]. */
    fun discard() {
        val run = failed ?: return
        run.worker.execute(run::close)
        failed = null
        failure = null
        listener.onChanged()
    }

    /** Throw the dictation away. */
    fun cancel() {
        val run = run ?: return
        run.recorder?.stop()
        run.worker.execute(run::close)
        this.run = null
        state = State.Idle
        listener.onChanged()
    }

    /** For good: a running dictation still finishes, and its text is handed over. */
    fun close() {
        closed = true
        stop()
        discard()
    }

    private fun fail(message: String) {
        run?.recorder?.stop()
        end(Transcript.Failed(message))
    }

    private fun end(result: Transcript) {
        val run = run
        val note = listOfNotNull(reason, result.problem()).joinToString(". ").ifEmpty { null }
        this.run = null
        state = State.Idle
        if (result is Transcript.Failed && run?.dictation != null && !closed) {
            failed = run
            failure = note
            return listener.onDone(null, null)
        }
        // Without a final text, what was heard so far is better than nothing.
        listener.onDone((result as? Transcript.Text)?.text ?: preview.ifEmpty { null }, note)
    }

    private inner class Run : DictationEvents {
        // Starting loads the speech model and finishing waits for the text, so both
        // run here, in the order they were asked for. Each run has its own, as a
        // server that hangs would hold up the next one.
        val worker = Dispatchers.IO.limitedParallelism(1).asExecutor()
        var recorder: Recorder? = null
        private val startedAt = SystemClock.elapsedRealtime()
        var dictation: Dictation? = null
            private set
        // What was recorded while the dictation was still starting.
        private val waiting = ArrayList<ByteArray>()
        private val startedInCall = inCall()

        /** Some sound arrived: a microphone that is off sends only zeros. */
        @Volatile private var hears = false
        private var silenced = false

        /**
         * Ends the dictation on silence, after [MAX_SECS], and when the
         * microphone is off or gone.
         */
        val watcher = object : Runnable {
            override fun run() {
                if (this@Dictator.run !== this@Run || state != State.Listening) return
                val running = SystemClock.elapsedRealtime() - startedAt
                // Twice in a row, as it can pass while the microphone starts.
                val taken = silenced && recorder?.silenced() == true
                silenced = recorder?.silenced() == true
                val silence = prefs.silenceStopSecs
                when {
                    inCall() && !startedInCall -> stop("A call took the microphone")
                    taken -> stop("The microphone is off, or another app is using it")
                    !hears && running > GIVE_UP_MS -> stop("No sound came from the microphone")
                    running > MAX_SECS * 1000L -> stop("Stopped after ${MAX_SECS / 60} minutes, the longest it listens")
                    silent(silence) -> stop("Stopped after $silence seconds of silence")
                    else -> {
                        if (!hears && running > NO_SOUND_MS) hint("No sound from the microphone. Is it muted?")
                        main.postDelayed(this, WATCH_MS)
                    }
                }
            }
        }

        private fun hint(text: String) {
            if (run === this && state == State.Listening) hint = text
        }

        private fun inCall() = audio.mode == AudioManager.MODE_IN_CALL || audio.mode == AudioManager.MODE_IN_COMMUNICATION

        @Synchronized
        fun push(pcm: ByteArray) {
            if (!hears && pcm.any { it != 0.toByte() }) {
                hears = true
                main.post { hint("Listening…") }
            }
            dictation?.pushPcm16(pcm) ?: waiting.add(pcm)
        }

        @Synchronized
        fun open(started: Dictation) {
            waiting.forEach(started::pushPcm16)
            waiting.clear()
            dictation = started
        }

        @Synchronized
        private fun silent(secs: Int) = secs > 0 && dictation?.silentFor(secs.toULong() * 1000UL) == true

        /**
         * Null when the dictation never started, which [fail] reports. One that
         * failed is kept, to transcribe it again with another [source].
         */
        fun finish(source: Source? = null): Transcript? {
            val dictation = take() ?: return null
            val result = if (source == null) dictation.finish() else dictation.retry(source)
            if (result is Transcript.Failed) keep(dictation) else dictation.close()
            return result
        }

        @Synchronized
        private fun keep(failed: Dictation) {
            dictation = failed
        }

        fun close() {
            take()?.close()
        }

        @Synchronized
        private fun take() = dictation.also { dictation = null }

        override fun commit(text: String) = update { committed = text }

        // "…" stands for an utterance that is still being spoken.
        override fun partial(text: String) = update { partial = text.takeIf { it != "…" } ?: "" }

        override fun level(rms: Float) {
            main.post {
                if (run === this && state == State.Listening) level = toLevel(rms)
            }
        }

        // The final text may still work out, and if not, that error is shown.
        override fun error(message: String) {
            Log.w(TAG, "live preview: $message")
        }

        private fun update(change: () -> Unit) {
            main.post {
                if (run === this) {
                    change()
                    listener.onChanged()
                }
            }
        }
    }

    private companion object {
        const val TAG = "ears"
        const val NOT_SET_UP = "Choose what transcribes in the ears app"
        const val SAMPLE_RATE = 16000
        const val WATCH_MS = 300L
        const val MAX_SECS = 120
        const val NO_SOUND_MS = 2000L
        const val GIVE_UP_MS = 8000L

        /** RMS to 0..1 on a log scale: -55 dB (room noise) to -15 dB (loud speech). */
        fun toLevel(rms: Float): Float {
            val db = 20 * log10(maxOf(rms, 1e-6f))
            return ((db + 55) / 40).coerceIn(0f, 1f)
        }
    }
}

/** What to tell the user when a dictation brought no text. */
private fun Transcript.problem(): String? = when (this) {
    is Transcript.Text -> null
    is Transcript.NoSpeech, is Transcript.NoText -> "No speech detected"
    is Transcript.Failed -> "Transcription failed: $message"
}
