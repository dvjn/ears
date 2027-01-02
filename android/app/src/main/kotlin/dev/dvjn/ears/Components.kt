package dev.dvjn.ears

import android.os.Build
import android.view.View
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FloatingActionButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.LargeFloatingActionButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.setViewTreeLifecycleOwner
import androidx.savedstate.SavedStateRegistryController
import androidx.savedstate.SavedStateRegistryOwner
import androidx.savedstate.setViewTreeSavedStateRegistryOwner

/** Material 3 as it comes, in the colors of the phone since Android 12. */
@Composable
fun EarsTheme(content: @Composable () -> Unit) {
    val context = LocalContext.current
    val dark = isSystemInDarkTheme()
    val colors = when {
        Build.VERSION.SDK_INT >= 31 -> if (dark) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
        dark -> darkColorScheme()
        else -> lightColorScheme()
    }
    MaterialTheme(colors, content = content)
}

/** [label] is for screen readers; null where there is text next to it. */
@Composable
fun Symbol(icon: Int, label: String? = null) = Icon(painterResource(icon), label)

/** How loud the microphone is, 0 to 1. */
@Composable
fun Level(level: () -> Float, modifier: Modifier = Modifier) =
    LinearProgressIndicator(level, modifier.clearAndSetSemantics {}, drawStopIndicator = {})

/** The newest words of [text], always [lines] high, so that nothing around it moves. Screen readers speak it when it is [news]. */
@Composable
fun TailText(text: String, news: Boolean, lines: Int = 2) {
    val style = MaterialTheme.typography.bodyMedium
    // Lines grow with the font, which Android scales less the larger it is.
    val line = with(LocalDensity.current) { style.fontSize.toDp() } * (style.lineHeight.value / style.fontSize.value)
    Text(
        text,
        Modifier
            .heightIn(max = line * lines)
            .verticalScroll(rememberScrollState(), reverseScrolling = true)
            .semantics { if (news) liveRegion = LiveRegionMode.Polite },
        minLines = lines,
        style = style,
    )
}

/** Starts and stops a dictation. [off] is where there can't be one. */
@Composable
fun MicButton(state: Dictator.State, off: Boolean = false, onClick: () -> Unit) {
    val listening = state == Dictator.State.Listening
    val working = state == Dictator.State.Working
    val colors = MaterialTheme.colorScheme
    LargeFloatingActionButton(
        onClick = { if (!working && !off) onClick() },
        modifier = Modifier.semantics { if (working || off) disabled() },
        containerColor = when {
            off -> colors.surfaceContainerHighest
            listening -> colors.error
            else -> FloatingActionButtonDefaults.containerColor
        },
    ) {
        Box(Modifier.size(FloatingActionButtonDefaults.LargeIconSize), propagateMinConstraints = true) {
            when {
                working -> CircularProgressIndicator(Modifier.semantics { contentDescription = "Transcribing" })
                listening -> Symbol(R.drawable.ic_stop, "Stop")
                else -> Symbol(R.drawable.ic_mic, "Dictate")
            }
        }
    }
}

/** What can be done about a [Dictator.failure], and as much as is known of what was said. */
@Composable
fun Failed(dictator: Dictator, modifier: Modifier = Modifier, heard: String = dictator.preview) = Column(modifier) {
    if (heard.isNotEmpty()) TailText(heard, news = false)
    Text(
        dictator.failure ?: "",
        Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        MaterialTheme.colorScheme.error,
        maxLines = 2,
        overflow = TextOverflow.Ellipsis,
        style = MaterialTheme.typography.bodyMedium,
    )
    Row(Modifier.align(Alignment.End)) {
        TextButton(dictator::discard) { Text("Discard") }
        FilledTonalButton(dictator::retry) { Text("Try again") }
    }
}

/** Lets a service show Compose, which looks for what an activity has around it. */
class ComposeHost : SavedStateRegistryOwner {
    private val saved = SavedStateRegistryController.create(this)
    override val lifecycle = LifecycleRegistry(this)
    override val savedStateRegistry get() = saved.savedStateRegistry

    init {
        saved.performRestore(null)
        lifecycle.currentState = Lifecycle.State.RESUMED
    }

    /** [root] is the topmost view of a window. */
    fun attach(root: View) {
        root.setViewTreeLifecycleOwner(this)
        root.setViewTreeSavedStateRegistryOwner(this)
    }

    fun close() {
        lifecycle.currentState = Lifecycle.State.DESTROYED
    }
}
