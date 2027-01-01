package dev.dvjn.ears

import android.os.Build
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.clearAndSetSemantics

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
    LinearProgressIndicator(level, modifier.clearAndSetSemantics {})

/** Up to three lines, and always the newest words. */
@Composable
fun TailText(text: String, modifier: Modifier = Modifier) {
    val max = with(LocalDensity.current) { LocalTextStyle.current.lineHeight.toDp() * 3 }
    Text(text, modifier.heightIn(max = max).verticalScroll(rememberScrollState(), reverseScrolling = true), minLines = 2)
}
