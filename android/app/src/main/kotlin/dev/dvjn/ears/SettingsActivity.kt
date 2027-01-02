package dev.dvjn.ears

import android.content.ComponentName
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.view.inputmethod.InputMethodManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExposedDropdownMenu
import androidx.compose.material3.ExposedDropdownMenuAnchorType
import androidx.compose.material3.ExposedDropdownMenuBox
import androidx.compose.material3.ExposedDropdownMenuDefaults
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedSecureTextField
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import uniffi.ears_ffi.EarsException
import uniffi.ears_ffi.ServerInfo
import uniffi.ears_ffi.checkServer
import uniffi.ears_ffi.coreVersion
import uniffi.ears_ffi.prepareDevice
import uniffi.ears_ffi.unloadDevice

/** What transcribes, how recordings end, and dictating into other apps. Changes save by themselves. */
class SettingsActivity : ComponentActivity() {
    private val prefs by lazy { Prefs(this) }
    private var buttonOn by mutableStateOf(false)
    private var keyboardOn by mutableStateOf(false)

    @OptIn(ExperimentalMaterial3Api::class)
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            EarsTheme {
                Scaffold(
                    topBar = {
                        TopAppBar(
                            title = { Text("Settings") },
                            navigationIcon = { IconButton(::finish) { Symbol(R.drawable.ic_back, "Back") } },
                        )
                    },
                ) { bars ->
                    Column(Modifier.padding(bars).consumeWindowInsets(bars).imePadding().verticalScroll(rememberScrollState())) {
                        Transcription(prefs)
                        Recording(prefs)
                        OtherApps(prefs, buttonOn, keyboardOn)
                        Text("ears ${coreVersion()}", INSET, style = MaterialTheme.typography.bodySmall)
                    }
                }
            }
        }
    }

    /** These may have changed in Android's settings. */
    override fun onResume() {
        super.onResume()
        val service = ComponentName(this, FloatingButtonService::class.java)
        buttonOn = Settings.Secure.getString(contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES)
            ?.split(':')?.any { ComponentName.unflattenFromString(it) == service } == true
        keyboardOn = getSystemService(InputMethodManager::class.java).enabledInputMethodList.any { it.packageName == packageName }
    }
}

private val INSET = Modifier.padding(horizontal = 16.dp, vertical = 8.dp)

@Composable
private fun Section(title: String) =
    Text(title, INSET.semantics { heading() }, MaterialTheme.colorScheme.primary, style = MaterialTheme.typography.titleSmall)

/** Whether the chosen transcriber is ready. */
private data class Status(val text: String, val busy: Boolean = false, val failed: Boolean = false)

@Composable
private fun ColumnScope.Transcription(prefs: Prefs) {
    var chosen by remember { mutableStateOf(prefs.transcriber) }
    var tries by remember { mutableIntStateOf(0) }
    var models by remember { mutableStateOf(emptyList<String>()) }
    var status by remember { mutableStateOf(Status("")) }

    LaunchedEffect(chosen, tries) {
        status = try {
            when (chosen) {
                null -> Status("Choose what turns your speech into text.")
                Prefs.Transcriber.Device -> {
                    status = Status("Getting the speech model (35 MB, once)…", busy = true)
                    checks.async { prepareDevice(prefs.dataDir) }.await()
                    Status("Ready")
                }
                Prefs.Transcriber.Server -> {
                    status = Status("Checking…", busy = true)
                    models = emptyList()
                    val info = prefs.checkServerAsync().await()
                    if (info == null) {
                        Status("Enter the server's URL")
                    } else {
                        models = info.models
                        Status(if (info.streaming) "Connected. Text appears as you speak." else "Connected. Text appears when you pause.")
                    }
                }
            }
        } catch (e: EarsException) {
            Status(e.message ?: "Something went wrong", failed = true)
        }
    }

    Section("Transcription")
    Column(Modifier.selectableGroup()) {
        @Composable
        fun Choice(transcriber: Prefs.Transcriber, name: String, about: String) = ListItem(
            selected = chosen == transcriber,
            onClick = {
                chosen = transcriber
                prefs.transcriber = transcriber
            },
            leadingContent = { RadioButton(chosen == transcriber, onClick = null) },
            supportingContent = { Text(about) },
        ) { Text(name) }
        Choice(Prefs.Transcriber.Device, "This device", "Runs on the phone. English only. 35 MB download, once.")
        Choice(Prefs.Transcriber.Server, "Server", "ears-stt or an OpenAI-compatible API")
    }
    if (chosen == Prefs.Transcriber.Server) {
        ServerFields(prefs) { tries++ }
        Picker("Model", models.associateWith { it }, prefs.serverModel, "The server's default") { prefs.serverModel = it }
        Picker("Language", LANGUAGES, prefs.language) { prefs.language = it }
    }
    if (status.busy) LinearProgressIndicator(INSET)
    Text(
        status.text,
        INSET.semantics { liveRegion = LiveRegionMode.Polite },
        if (status.failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
    )
    if (status.failed) TextButton({ tries++ }, INSET) { Text("Check again") }
}

/** One at a time, in the order they were asked for, and to the end even if the screen is gone by then. */
private val checks = CoroutineScope(SupervisorJob() + Dispatchers.IO.limitedParallelism(1))

/** Keeps what it finds out. Null without an address. */
private fun Prefs.checkServerAsync(): Deferred<ServerInfo?> {
    val url = serverUrl
    val key = serverKey
    return checks.async {
        unloadDevice()
        if (url.isEmpty()) return@async null
        val info = checkServer(url, key)
        if (url == serverUrl) {
            serverStreams = info.streaming
            if (info.models.isNotEmpty() && serverModel !in info.models) {
                serverModel = info.models.find { "medium.en" in it } ?: info.models[0]
            }
        }
        info
    }
}

private fun host(url: String) = Uri.parse(url).run { scheme to authority }

/** The key goes to this address, so both are saved and checked only when the user is done with a field. */
@Composable
private fun ServerFields(prefs: Prefs, onSaved: () -> Unit) {
    val focus = LocalFocusManager.current
    var url by rememberSaveable { mutableStateOf(prefs.serverUrl) }
    val key = remember { TextFieldState(prefs.serverKey) } // Not in the saved state, which Android writes to disk.
    fun save(): Boolean {
        val address = url.trim()
        val secret = key.text.trim().toString()
        if (address == prefs.serverUrl && secret == prefs.serverKey) return false
        if (address != prefs.serverUrl) {
            // What is known is about the old address, and the key was given to it alone.
            prefs.serverModel = ""
            prefs.serverStreams = false
            if (prefs.serverUrl.isNotEmpty() && host(address) != host(prefs.serverUrl) && secret == prefs.serverKey) key.clearText()
        }
        prefs.serverUrl = address
        prefs.serverKey = key.text.toString()
        onSaved()
        return true
    }
    // Compose also reports that a field has no focus when it first shows it, and when the window goes.
    var used by remember { mutableStateOf(false) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val saving = INSET.fillMaxWidth().onFocusChanged {
        if (it.isFocused) used = true else if (used && lifecycle.currentState == Lifecycle.State.RESUMED) save()
    }
    val activity = LocalActivity.current
    LifecycleEventEffect(Lifecycle.Event.ON_PAUSE) {
        // The check above may not get to run any more.
        if (activity?.isFinishing == true && save()) prefs.checkServerAsync()
    }
    OutlinedTextField(
        url,
        { url = it },
        saving,
        label = { Text("Server URL") },
        placeholder = { Text("https://…/v1") },
        supportingText = if (url.trim().startsWith("http://", ignoreCase = true)) {
            { Text("http sends your speech and the API key unencrypted. Use it only on a network you trust.") }
        } else {
            null
        },
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Done),
        keyboardActions = KeyboardActions(onDone = { focus.clearFocus() }),
        singleLine = true,
    )
    OutlinedSecureTextField(key, saving, label = { Text("API key") }, onKeyboardAction = { focus.clearFocus() })
}

/** A menu of [options], from what is saved to what is shown. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Picker(label: String, options: Map<String, String>, saved: String, none: String = saved, onPick: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    var picked by remember(saved) { mutableStateOf(saved) }
    ExposedDropdownMenuBox(open, { open = it }, INSET) {
        OutlinedTextField(
            options[picked] ?: picked.ifEmpty { none },
            {},
            Modifier.fillMaxWidth().menuAnchor(ExposedDropdownMenuAnchorType.PrimaryNotEditable),
            readOnly = true,
            label = { Text(label) },
            trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(open) },
        )
        ExposedDropdownMenu(open, { open = false }) {
            for ((value, name) in options) {
                DropdownMenuItem({ Text(name) }, {
                    picked = value
                    onPick(value)
                    open = false
                })
            }
        }
    }
}

@Composable
private fun Recording(prefs: Prefs) {
    var secs by rememberSaveable { mutableStateOf(prefs.silenceStopSecs.toString()) }
    Section("Recording")
    OutlinedTextField(
        secs,
        {
            secs = it
            prefs.silenceStopSecs = it.toIntOrNull() ?: 0
        },
        INSET.fillMaxWidth(),
        label = { Text("Stop after silence") },
        suffix = { Text("seconds") },
        supportingText = { Text("0 keeps listening until you tap stop") },
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
        singleLine = true,
    )
}

@Composable
private fun OtherApps(prefs: Prefs, buttonOn: Boolean, keyboardOn: Boolean) {
    val context = LocalContext.current
    var explaining by rememberSaveable { mutableStateOf(false) }
    var autoStart by remember { mutableStateOf(prefs.autoStart) }
    var trial by rememberSaveable { mutableStateOf("") }
    val supported = Build.VERSION.SDK_INT >= 33
    fun show(settings: String) = context.startActivity(Intent(settings))

    Section("Dictate into other apps")
    ListItem(
        onClick = { if (buttonOn) show(Settings.ACTION_ACCESSIBILITY_SETTINGS) else explaining = true },
        enabled = supported,
        supportingContent = {
            Text(if (supported) "A mic button above your keyboard, in any app" else "Needs Android 13 or later")
        },
        trailingContent = { Text(if (buttonOn) "On" else "Off") },
    ) { Text("Floating button") }
    ListItem(
        onClick = { show(Settings.ACTION_INPUT_METHOD_SETTINGS) },
        supportingContent = { Text("A keyboard that types what you say") },
        trailingContent = { Text(if (keyboardOn) "On" else "Off") },
    ) { Text("Voice keyboard") }
    if (keyboardOn) {
        ListItem(
            onClick = { context.getSystemService(InputMethodManager::class.java).showInputMethodPicker() },
        ) { Text("Switch keyboard") }
        ListItem(
            checked = autoStart,
            onCheckedChange = {
                autoStart = it
                prefs.autoStart = it
            },
            trailingContent = { Switch(autoStart, onCheckedChange = null) },
        ) { Text("Listen when the keyboard opens") }
    }
    OutlinedTextField(trial, { trial = it }, INSET.fillMaxWidth(), label = { Text("Try it here") })

    if (explaining) {
        @Composable
        fun Action(label: String, onClick: () -> Unit = {}) = TextButton({
            explaining = false
            onClick()
        }) { Text(label) }
        AlertDialog(
            onDismissRequest = { explaining = false },
            title = { Text("The floating button needs Accessibility access") },
            text = { Text(stringResource(R.string.floating_button_description) + ACCESS, Modifier.verticalScroll(rememberScrollState())) },
            confirmButton = { Action("Continue") { show(Settings.ACTION_ACCESSIBILITY_SETTINGS) } },
            dismissButton = {
                Row {
                    Action("App info", context::openAppInfo)
                    Action("Not now")
                }
            },
        )
    }
}

/** Goes on from the service's description, which Android shows in its settings too. */
private const val ACCESS = "\n\n" +
    "In the next screen, open \"ears floating button\" and turn it on.\n\n" +
    "If Android says the setting is restricted, which it does for apps from outside a store: open App " +
    "info, tap ⋮, then Allow restricted settings, and try again."

private val LANGUAGES = mapOf(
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
