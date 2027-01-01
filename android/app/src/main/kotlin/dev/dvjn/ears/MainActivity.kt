package dev.dvjn.ears

import android.Manifest
import android.app.Application
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts.RequestPermission
import androidx.activity.viewModels
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FloatingActionButtonDefaults
import androidx.compose.material3.IconButton
import androidx.compose.material3.LargeFloatingActionButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.keepScreenOn
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.AndroidViewModel

/** The app's own dictation, which goes on when Android rebuilds the window. */
class AppDictation(app: Application) : AndroidViewModel(app), Dictator.Listener {
    private val prefs = Prefs(app)
    val dictator = Dictator(app, this)
    var text by mutableStateOf(prefs.lastText)
        private set
    var problem by mutableStateOf<String?>(null)
        private set

    fun start() {
        problem = dictator.start()
    }

    override fun onChanged() {
        // Kept in case the app is ended before the final text is there.
        if (dictator.state == Dictator.State.Working) dictator.preview.ifEmpty { null }?.let { prefs.lastText = it }
    }

    override fun onDone(text: String?, note: String?) {
        if (text != null) {
            this.text = text
            prefs.lastText = text
        }
        problem = note
    }

    override fun onCleared() = dictator.close()
}

/** What is missing before the app can dictate. */
enum class Missing(val why: String, val fix: String) {
    Transcriber("Choose what turns your speech into text.", "Set up"),
    Microphone("ears needs the microphone. It listens only while you dictate.", "Allow microphone"),
    RefusedMicrophone("ears needs the microphone. It listens only while you dictate.", "Open app settings"),
}

class MainActivity : ComponentActivity() {
    private val dictation: AppDictation by viewModels()
    private var missing by mutableStateOf<Missing?>(null)
    private val askForMic = registerForActivityResult(RequestPermission()) { allowed ->
        // Once refused for good, Android doesn't ask again.
        if (!allowed && !shouldShowRequestPermissionRationale(Manifest.permission.RECORD_AUDIO)) {
            missing = Missing.RefusedMicrophone
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent { EarsTheme { DictateScreen(dictation, missing, ::fix) { open(SettingsActivity::class.java) } } }
        if (savedInstanceState == null && intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY == 0) answer(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        answer(intent)
    }

    /** The user tapped the keyboard or the floating button, which may not use the microphone yet. */
    private fun answer(intent: Intent) {
        if (intent.action == ALLOW_MIC && !dictation.dictator.micAllowed()) askForMic.launch(Manifest.permission.RECORD_AUDIO)
    }

    override fun onResume() {
        super.onResume()
        missing = when {
            Prefs(this).source() == null -> Missing.Transcriber
            dictation.dictator.micAllowed() -> null
            else -> missing.takeIf { it == Missing.RefusedMicrophone } ?: Missing.Microphone
        }
    }

    override fun onStop() {
        // The microphone is only for while this is on the screen. What was said is kept.
        if (!isChangingConfigurations) dictation.dictator.stop()
        super.onStop()
    }

    private fun fix(what: Missing) = when (what) {
        Missing.Transcriber -> open(SettingsActivity::class.java)
        Missing.Microphone -> askForMic.launch(Manifest.permission.RECORD_AUDIO)
        Missing.RefusedMicrophone -> openAppInfo()
    }

    companion object {
        const val ALLOW_MIC = "dev.dvjn.ears.ALLOW_MIC"
    }
}

/** Open one of the app's windows, from the services too. */
fun Context.open(window: Class<*>, action: String? = null) =
    startActivity(Intent(this, window).setAction(action).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))

fun Context.openAppInfo() =
    startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null)))

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DictateScreen(dictation: AppDictation, missing: Missing?, onFix: (Missing) -> Unit, onSettings: () -> Unit) {
    val dictator = dictation.dictator
    val state = dictator.state
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("ears") },
                actions = { IconButton(onSettings) { Symbol(R.drawable.ic_settings, "Settings") } },
            )
        },
    ) { bars ->
        Column(Modifier.padding(bars).fillMaxSize().padding(16.dp), horizontalAlignment = Alignment.CenterHorizontally) {
            Column(Modifier.weight(1f).align(Alignment.Start)) {
                if (missing != null) {
                    Text(missing.why)
                    Button({ onFix(missing) }, Modifier.padding(top = 8.dp)) { Text(missing.fix) }
                } else {
                    Transcript(dictation, Modifier.weight(1f, fill = false))
                }
            }
            Text(
                when (state) {
                    Dictator.State.Idle -> dictation.problem ?: ""
                    Dictator.State.Listening -> "Listening. Tap to stop."
                    Dictator.State.Working -> "Transcribing…"
                },
                Modifier.padding(16.dp).semantics { liveRegion = LiveRegionMode.Polite },
                color = if (state == Dictator.State.Idle) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                style = MaterialTheme.typography.bodyMedium,
            )
            Box(Modifier.height(20.dp)) { if (state == Dictator.State.Listening) Level({ dictator.level }) }
            MicButton(state) {
                when {
                    state == Dictator.State.Listening -> dictator.stop()
                    missing != null -> onFix(missing)
                    else -> dictation.start()
                }
            }
        }
    }
}

/** What is being said, or what was said last with a button to copy it. */
@Composable
private fun Transcript(dictation: AppDictation, modifier: Modifier) {
    val dictator = dictation.dictator
    val busy = dictator.state != Dictator.State.Idle
    val text = if (busy) dictator.preview else dictation.text
    // While listening, the newest words stay in view.
    SelectionContainer(modifier.verticalScroll(rememberScrollState(), reverseScrolling = busy)) {
        Text(text.ifEmpty { if (busy) dictator.hint else "Tap the microphone and speak." })
    }
    if (busy) Spacer(Modifier.keepScreenOn())
    if (!busy && text.isNotEmpty()) CopyButton(text)
}

@Composable
private fun CopyButton(text: String) {
    val context = LocalContext.current
    FilledTonalButton(
        onClick = {
            context.copyText(text)
            // Later versions show it themselves.
            if (Build.VERSION.SDK_INT < 33) Toast.makeText(context, "Copied", Toast.LENGTH_SHORT).show()
        },
        modifier = Modifier.padding(top = 8.dp),
    ) {
        Symbol(R.drawable.ic_copy)
        Spacer(Modifier.width(ButtonDefaults.IconSpacing))
        Text("Copy")
    }
}

@Composable
private fun MicButton(state: Dictator.State, onClick: () -> Unit) {
    val listening = state == Dictator.State.Listening
    val working = state == Dictator.State.Working
    LargeFloatingActionButton(
        onClick = { if (!working) onClick() },
        modifier = Modifier.semantics { if (working) disabled() },
        containerColor = if (listening) MaterialTheme.colorScheme.error else FloatingActionButtonDefaults.containerColor,
    ) {
        Box(Modifier.size(FloatingActionButtonDefaults.LargeIconSize), propagateMinConstraints = true) {
            when {
                working -> CircularProgressIndicator()
                listening -> Symbol(R.drawable.ic_stop, "Stop")
                else -> Symbol(R.drawable.ic_mic, "Dictate")
            }
        }
    }
}
