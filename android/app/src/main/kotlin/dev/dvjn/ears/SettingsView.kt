package dev.dvjn.ears

import android.annotation.SuppressLint
import android.app.Activity
import android.app.AlertDialog
import android.content.ComponentName
import android.content.Intent
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.text.Editable
import android.text.InputType
import android.text.SpannableStringBuilder
import android.text.TextWatcher
import android.text.style.AbsoluteSizeSpan
import android.text.style.ForegroundColorSpan
import android.view.View
import android.view.inputmethod.InputMethodManager
import android.widget.CheckBox
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.RadioButton
import android.widget.ScrollView
import android.widget.TextView
import java.util.concurrent.Executors
import uniffi.ears_ffi.EarsException
import uniffi.ears_ffi.checkServer
import uniffi.ears_ffi.coreVersion
import uniffi.ears_ffi.prepareDevice
import uniffi.ears_ffi.unloadDevice

/** What transcribes, how recordings end, and dictating into other apps. Changes save by themselves. */
@SuppressLint("ViewConstructor")
class SettingsView(private val activity: Activity, private val p: Palette) : ScrollView(activity) {
    private val prefs = Prefs(activity)
    private val main = Handler(Looper.getMainLooper())
    private val worker = Executors.newSingleThreadExecutor { Thread(it, "ears-check") }

    /** Counts the checks, so a late answer to an old one is ignored. */
    private var checks = 0
    private var checked: Pair<String, String>? = null
    private var models = emptyList<String>()

    private val device = choice("This device", "no server, English only", Prefs.Transcriber.Device)
    private val server = choice("Server", "ears-stt or an OpenAI-compatible API", Prefs.Transcriber.Server)
    private val status = activity.label("", 14f, p.dim).apply { accessibilityLiveRegion = ACCESSIBILITY_LIVE_REGION_POLITE }
    private val checkAgain = activity.button("Check again", p) {
        prefs.serverUrl = url.text.toString()
        check()
    }
    private val model = activity.button("", p, ::pickModel)
    private val language = activity.button("", p, ::pickLanguage)
    // The key goes to this address, so a half-typed one is neither kept nor checked.
    private val url = input(prefs.serverUrl, TEXT or InputType.TYPE_TEXT_VARIATION_URI, "https://…/v1", ::keepServer) { showHttpNote() }
        .apply { id = R.id.server_url }
    private val key = input(prefs.serverKey, TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD, onLeave = ::keepServer) { prefs.serverKey = it }
        .apply { isSaveEnabled = false }
    private val httpNote = activity.label(
        "http sends your speech and the API key unencrypted. Use it only on a network you trust.", 14f, p.dim,
    )
    private val serverFields = column {
        add(activity.label("Server URL", 14f, p.dim))
        add(url)
        add(httpNote, 4)
        add(activity.label("API key", 14f, p.dim), 12)
        add(key)
        add(activity.label("Model", 14f, p.dim), 12)
        add(model, 4)
        add(activity.label("Language", 14f, p.dim), 12)
        add(language, 4)
    }

    private val buttonState = activity.label("", 14f, p.dim)
    private val buttonSetup = activity.button("Turn on", p) { setUpButton() }
    private val keyboardState = activity.label("", 14f, p.dim)
    private val keyboardSetup = activity.button("Turn on", p) {
        activity.startActivity(Intent(Settings.ACTION_INPUT_METHOD_SETTINGS))
    }
    private val keyboardSwitch = activity.button("Switch keyboard", p) { keyboards().showInputMethodPicker() }

    init {
        isFillViewport = true
        addView(
            column {
                setPadding(activity.px(16), activity.px(8), activity.px(16), activity.px(32))
                add(title("Transcription"))
                add(card {
                    add(device)
                    add(server)
                    add(serverFields, 8)
                    add(status, 12)
                    add(checkAgain, 8)
                }, 8)

                add(title("Recording"), 24)
                add(card {
                    add(activity.label("Stop after silence", 16f, p.text))
                    add(activity.label("Ends the recording by itself after this many seconds. 0 turns this off", 14f, p.dim))
                    add(input(prefs.silenceStopSecs.toString(), InputType.TYPE_CLASS_NUMBER) {
                        prefs.silenceStopSecs = it.toIntOrNull() ?: 0
                    })
                }, 8)

                add(title("Dictate into other apps"), 24)
                add(activity.label("Two ways, each optional.", 14f, p.dim), 4)
                add(card {
                    add(activity.label("Floating button", 16f, p.text))
                    add(activity.label(
                        "A small button over your own keyboard. Tap it and speak, and the text goes in at the cursor, " +
                            "with the keyboard still open. Drag it up or down if it is in the way.",
                        14f, p.dim,
                    ), 4)
                    add(buttonState, 12)
                    add(buttonSetup, 8)
                }, 8)
                add(card {
                    add(activity.label("Voice keyboard", 16f, p.text))
                    add(activity.label(
                        "A keyboard to switch to when you want to speak. The text goes in at the cursor when you stop.",
                        14f, p.dim,
                    ), 4)
                    add(keyboardState, 12)
                    add(keyboardSetup, 8)
                    add(keyboardSwitch, 8)
                    add(CheckBox(activity).apply {
                        text = "Start listening when the keyboard opens"
                        setTextColor(p.text)
                        isChecked = prefs.autoStart
                        setOnCheckedChangeListener { _, on -> prefs.autoStart = on }
                    }, 8)
                }, 12)
                add(input("", TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE or InputType.TYPE_TEXT_FLAG_CAP_SENTENCES, "Try it here") {}, 12)

                add(activity.label("ears ${coreVersion()}", 13f, p.dim), 24)
            },
        )
        showChoice()
        showHttpNote()
        if (prefs.transcriber != null) check()
    }

    /** Look again at what may have changed outside the app. */
    fun refresh() {
        val button = ComponentName(activity, FloatingButtonService::class.java).flattenToString()
        val buttonOn = Settings.Secure.getString(activity.contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES)
            ?.split(':')?.any { ComponentName.unflattenFromString(it)?.flattenToString() == button } == true
        val supported = Build.VERSION.SDK_INT >= 33
        buttonState.text = when {
            !supported -> "Needs Android 13 or later"
            buttonOn -> "On"
            else -> "Off"
        }
        buttonState.setTextColor(if (buttonOn) p.ok else p.dim)
        buttonSetup.visibility = if (supported) View.VISIBLE else View.GONE
        buttonSetup.text = if (buttonOn) "Turn off" else "Turn on"

        val keyboardOn = keyboards().enabledInputMethodList.any { it.packageName == activity.packageName }
        keyboardState.text = if (keyboardOn) "On" else "Off"
        keyboardState.setTextColor(if (keyboardOn) p.ok else p.dim)
        keyboardSetup.text = if (keyboardOn) "Turn off" else "Turn on"
        keyboardSwitch.visibility = if (keyboardOn) View.VISIBLE else View.GONE
    }

    // ---- Transcription -----------------------------------------------------

    private fun choose(transcriber: Prefs.Transcriber) {
        if (prefs.transcriber == transcriber) return
        prefs.transcriber = transcriber
        if (transcriber == Prefs.Transcriber.Server) worker.execute { unloadDevice() }
        showChoice()
        check()
    }

    private fun showChoice() {
        val chosen = prefs.transcriber
        device.isChecked = chosen == Prefs.Transcriber.Device
        server.isChecked = chosen == Prefs.Transcriber.Server
        serverFields.visibility = if (server.isChecked) View.VISIBLE else View.GONE
        model.text = prefs.serverModel.ifEmpty { "The server's default" }
        language.text = LANGUAGES.find { it.first == prefs.language }?.second ?: prefs.language
        if (chosen == null) say("Choose what turns your speech into text.")
    }

    private fun say(text: String, color: Int = p.dim, again: Boolean = false) {
        status.text = text
        status.setTextColor(color)
        checkAgain.visibility = if (again) View.VISIBLE else View.GONE
    }

    private fun showHttpNote() {
        httpNote.visibility = if (url.text.trim().startsWith("http://", ignoreCase = true)) View.VISIBLE else View.GONE
    }

    /** The user is done with the address or the key. */
    private fun keepServer() {
        prefs.serverUrl = url.text.toString()
        if (prefs.serverUrl to prefs.serverKey != checked) check()
    }

    /** Get the chosen transcriber ready, and show whether it is. */
    private fun check() {
        val mine = ++checks
        fun run(job: () -> (() -> Unit)) = worker.execute {
            val answer = try {
                job()
            } catch (e: EarsException) {
                { say(e.message ?: "Something went wrong", p.err, again = true) }
            }
            main.post { if (checks == mine) answer() }
        }
        when (prefs.transcriber) {
            null -> {}
            Prefs.Transcriber.Device -> {
                say("Getting the speech model (35 MB, first time only)…")
                run {
                    prepareDevice(prefs.dataDir);
                    { say("Ready · live preview", p.ok) }
                }
            }
            Prefs.Transcriber.Server -> {
                val url = prefs.serverUrl
                val key = prefs.serverKey
                checked = url to key
                if (url.isEmpty()) return say("Enter the server's URL")
                say("Checking…")
                run {
                    val info = checkServer(url, key);
                    {
                        models = info.models
                        prefs.serverStreams = info.streaming
                        if (models.isNotEmpty() && prefs.serverModel !in models) {
                            prefs.serverModel = models.find { "medium.en" in it } ?: models[0]
                        }
                        showChoice()
                        say(
                            if (info.streaming) "Connected · live preview" else "Connected · preview updates at pauses",
                            p.ok, again = true,
                        )
                    }
                }
            }
        }
    }

    private fun pickModel() {
        if (models.isEmpty()) return check()
        pick("Model", models, models.indexOf(prefs.serverModel)) { prefs.serverModel = models[it] }
    }

    private fun pickLanguage() =
        pick("Language", LANGUAGES.map { it.second }, LANGUAGES.indexOfFirst { it.first == prefs.language }) {
            prefs.language = LANGUAGES[it].first
        }

    private fun pick(title: String, names: List<String>, current: Int, onPick: (Int) -> Unit) {
        AlertDialog.Builder(activity)
            .setTitle(title)
            .setSingleChoiceItems(names.toTypedArray(), current) { dialog, i ->
                onPick(i)
                showChoice()
                dialog.dismiss()
            }
            .show()
    }

    // ---- Other apps --------------------------------------------------------

    private fun setUpButton() {
        val settings = Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)
        if (buttonSetup.text == "Turn off") return activity.startActivity(settings)
        AlertDialog.Builder(activity)
            .setTitle("The floating button needs Accessibility access")
            .setMessage(
                "Android only lets an app insert text into other apps with this access.\n\n" +
                    "ears uses it to see what type of field is selected and where the keyboard is, to show the button, " +
                    "and to insert your text. When it inserts, it reads the text around the cursor and the selected " +
                    "text, only to add a space and to check that yours arrived. It stays away from password fields, and " +
                    "it doesn't keep or send what is on your screen.\n\n" +
                    "In the next screen, open \"ears floating button\" and turn it on.\n\n" +
                    "If Android says the setting is restricted, which it does for apps from outside a store: open App " +
                    "info, tap ⋮, then Allow restricted settings, and try again.",
            )
            .setPositiveButton("Continue") { _, _ -> activity.startActivity(settings) }
            .setNeutralButton("App info") { _, _ -> activity.openAppInfo() }
            .setNegativeButton("Not now", null)
            .show()
    }

    private fun keyboards() = activity.getSystemService(InputMethodManager::class.java)

    // ---- Pieces ------------------------------------------------------------

    private fun column(fill: LinearLayout.() -> Unit) = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        fill()
    }

    private fun card(fill: LinearLayout.() -> Unit) = column {
        background = activity.rounded(p.surface, 14, p.line)
        setPadding(activity.px(16), activity.px(14), activity.px(16), activity.px(14))
        fill()
    }

    private fun LinearLayout.add(view: View, top: Int = 0) =
        addView(view, LinearLayout.LayoutParams(-1, -2).apply { topMargin = activity.px(top) })

    private fun title(text: String): TextView = activity.label(text, 18f, p.text).apply {
        if (Build.VERSION.SDK_INT >= 28) isAccessibilityHeading = true
    }

    private fun choice(name: String, about: String, transcriber: Prefs.Transcriber) = RadioButton(activity).apply {
        text = SpannableStringBuilder(name).append("\n")
            .append(about, AbsoluteSizeSpan(14, true), 0)
            .apply { setSpan(ForegroundColorSpan(p.dim), name.length, length, 0) }
        textSize = 16f
        setTextColor(p.text)
        minHeight = activity.px(56)
        setOnClickListener { choose(transcriber) }
    }

    private fun input(
        value: String,
        type: Int,
        hint: String = "",
        onLeave: () -> Unit = {},
        onChange: (String) -> Unit,
    ) = EditText(activity).apply {
        setText(value)
        this.hint = hint
        inputType = type
        setTextColor(p.text)
        setHintTextColor(p.dim)
        importantForAutofill = IMPORTANT_FOR_AUTOFILL_NO
        setOnFocusChangeListener { _, focused -> if (!focused) onLeave() }
        setOnEditorActionListener { _, _, _ ->
            onLeave()
            false // Still moves on, or closes the keyboard.
        }
        addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence, start: Int, count: Int, after: Int) {}
            override fun onTextChanged(s: CharSequence, start: Int, before: Int, count: Int) {}
            override fun afterTextChanged(s: Editable) = onChange(s.toString())
        })
    }

    private companion object {
        const val TEXT = InputType.TYPE_CLASS_TEXT

        val LANGUAGES = listOf(
            "" to "Auto-detect",
            "en" to "English",
            "es" to "Spanish",
            "fr" to "French",
            "de" to "German",
            "ja" to "Japanese",
            "zh" to "Chinese",
            "pt" to "Portuguese",
            "ru" to "Russian",
            "ko" to "Korean",
            "it" to "Italian",
            "nl" to "Dutch",
            "ar" to "Arabic",
            "hi" to "Hindi",
        )
    }
}
