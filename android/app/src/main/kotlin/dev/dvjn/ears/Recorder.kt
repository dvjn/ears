package dev.dvjn.ears

import android.annotation.SuppressLint
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Build
import android.util.Log

/**
 * Reads the microphone as 16-bit mono PCM and hands each ~20 ms chunk to
 * [onPcm]. Calls [onFailed] when the microphone ends by itself.
 */
class Recorder(
    private val sampleRate: Int,
    private val onPcm: (ByteArray) -> Unit,
    private val onFailed: () -> Unit,
) {
    @Volatile private var running = false
    private var record: AudioRecord? = null
    private var thread: Thread? = null

    /** False when the microphone couldn't be opened, usually a missing permission. */
    @SuppressLint("MissingPermission") // The callers check the permission first.
    fun start(): Boolean {
        val chunk = sampleRate / 50 * 2
        val min = AudioRecord.getMinBufferSize(
            sampleRate, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT,
        )
        val rec = try {
            AudioRecord(
                MediaRecorder.AudioSource.VOICE_RECOGNITION,
                sampleRate,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
                maxOf(min, chunk * 8),
            )
        } catch (e: Exception) {
            Log.w(TAG, "AudioRecord failed: $e")
            return false
        }
        try {
            rec.startRecording()
        } catch (e: IllegalStateException) {
            Log.w(TAG, "startRecording failed: $e")
        }
        if (rec.recordingState != AudioRecord.RECORDSTATE_RECORDING) {
            rec.release()
            return false
        }
        record = rec
        running = true
        thread = Thread({
            val buf = ByteArray(chunk)
            while (running) {
                val n = rec.read(buf, 0, buf.size)
                if (n > 0) onPcm(buf.copyOf(n))
                if (n < 0) {
                    Log.w(TAG, "reading the microphone failed: $n")
                    if (running) onFailed()
                    break
                }
            }
        }, "ears-recorder").also { it.start() }
        return true
    }

    /** Android gives this recording only silence: the microphone is turned off, or someone else has it. */
    fun silenced() = Build.VERSION.SDK_INT >= 29 && record?.activeRecordingConfiguration?.isClientSilenced == true

    fun stop() {
        running = false
        thread?.join(500)
        record?.let {
            try {
                it.stop()
            } catch (_: IllegalStateException) {
            }
            it.release()
        }
        record = null
        thread = null
    }

    private companion object {
        const val TAG = "ears"
    }
}
