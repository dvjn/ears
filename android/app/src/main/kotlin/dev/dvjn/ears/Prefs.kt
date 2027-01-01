package dev.dvjn.ears

import android.content.Context
import uniffi.ears_ffi.Source

/** Everything the user configures, in one SharedPreferences file. */
class Prefs(context: Context) {
    private val sp = context.getSharedPreferences("ears", Context.MODE_PRIVATE)

    /** Where the speech model for this device is kept. */
    val dataDir: String = context.noBackupFilesDir.path

    enum class Transcriber { Device, Server }

    /** What transcribes; null until the user has chosen. */
    var transcriber: Transcriber?
        get() = Transcriber.entries.find { it.name == sp.getString("transcriber", null) }
        set(v) = sp.edit().putString("transcriber", v?.name).apply()

    var serverUrl: String
        get() = text("server_url")
        set(v) = sp.edit().putString("server_url", v.trim()).apply()
    var serverKey: String
        get() = text("server_key")
        set(v) = sp.edit().putString("server_key", v.trim()).apply()
    var serverModel: String
        get() = text("server_model")
        set(v) = sp.edit().putString("server_model", v).apply()
    /** The server's live preview can stream; found out when it is checked. */
    var serverStreams: Boolean
        get() = sp.getBoolean("server_streams", false)
        set(v) = sp.edit().putBoolean("server_streams", v).apply()
    /** A language code, or empty to let the model detect it. */
    var language: String
        get() = text("language", "en")
        set(v) = sp.edit().putString("language", v).apply()

    /** Stop after this many seconds of silence once speech was heard; 0 never. */
    var silenceStopSecs: Int
        get() = sp.getInt("silence_stop", 3)
        set(v) = sp.edit().putInt("silence_stop", v).apply()
    /** Start listening as soon as the voice keyboard opens. */
    var autoStart: Boolean
        get() = sp.getBoolean("auto_start", false)
        set(v) = sp.edit().putBoolean("auto_start", v).apply()
    /** What was last dictated in the app. */
    var lastText: String
        get() = text("last_text")
        set(v) = sp.edit().putString("last_text", v).apply()
    /** How far above the keyboard the floating button sits, in pixels. */
    var buttonOffset: Int?
        get() = sp.getInt("button_offset", -1).takeIf { it >= 0 }
        set(v) = sp.edit().putInt("button_offset", v ?: -1).apply()

    /** What a dictation uses; null while that isn't set up. */
    fun source(): Source? = when (transcriber) {
        Transcriber.Device -> Source.Device(dataDir)
        Transcriber.Server -> if (serverUrl.isEmpty()) {
            null
        } else {
            Source.Server(serverUrl, serverKey, serverModel, language.ifEmpty { null }, serverStreams)
        }
        null -> null
    }

    private fun text(key: String, default: String = "") = sp.getString(key, default) ?: default
}
