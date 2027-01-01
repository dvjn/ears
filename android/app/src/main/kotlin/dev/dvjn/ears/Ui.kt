package dev.dvjn.ears

import android.app.Activity
import android.app.AlertDialog
import android.content.Context
import android.content.Intent
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.net.Uri
import android.provider.Settings
import android.view.View
import android.widget.Button
import android.widget.ImageButton
import android.widget.ImageView
import android.widget.TextView
import kotlin.math.abs

/** The desktop app's colors, light and dark. */
class Palette(context: Context) {
    val dark = context.resources.configuration.uiMode and
        Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES

    private fun pick(light: Long, dark: Long) = (if (this.dark) dark else light).toInt()

    val bg = pick(0xFFF5F5F2, 0xFF17181B)
    val surface = pick(0xFFFFFFFF, 0xFF1F2125)
    val raised = pick(0xFFECECE8, 0xFF292B31)
    val line = pick(0xFFDCDCD6, 0xFF32353C)
    val text = pick(0xFF1B1C1F, 0xFFECEDEF)
    val dim = pick(0xFF4F5359, 0xFFB3B7BE)
    val accent = pick(0xFF3554D1, 0xFF8AA4FF)
    val accentInk = pick(0xFFFFFFFF, 0xFF0E1533)
    val rec = pick(0xFFD63A2C, 0xFFFF6F61)
    val recInk = pick(0xFFFFFFFF, 0xFF2B0B08)
    val ok = pick(0xFF15774B, 0xFF4FC890)
    val err = pick(0xFFB3281C, 0xFFFF8578)
}

fun Context.px(dp: Int) = (dp * resources.displayMetrics.density).toInt()

fun Context.rounded(color: Int, radius: Int, stroke: Int? = null) = GradientDrawable().apply {
    setColor(color)
    cornerRadius = px(radius).toFloat()
    stroke?.let { setStroke(px(1), it) }
}

/** [background] that shows touches. */
fun pressable(background: Drawable, ink: Int): Drawable =
    RippleDrawable(ColorStateList.valueOf(ink and 0xFFFFFF or 0x33000000), background, null)

fun Context.label(text: String, size: Float, color: Int) = TextView(this).apply {
    this.text = text
    textSize = size
    setTextColor(color)
}

fun Context.button(label: String, p: Palette, onClick: () -> Unit) = Button(this).apply {
    text = label
    isAllCaps = false
    stateListAnimator = null
    setTextColor(p.text)
    background = pressable(rounded(p.raised, 10), p.text)
    setPadding(px(16), 0, px(16), 0)
    setOnClickListener { onClick() }
}

fun Activity.explain(title: String, why: String, go: String, onGo: () -> Unit) {
    AlertDialog.Builder(this)
        .setTitle(title)
        .setMessage(why)
        .setPositiveButton(go) { _, _ -> onGo() }
        .setNegativeButton("Not now", null)
        .show()
}

/** Open the app to do what is missing for a dictation: [MainActivity.ALLOW_MIC] or [MainActivity.SET_UP]. */
fun Context.openEars(action: String) =
    startActivity(Intent(this, MainActivity::class.java).setAction(action).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))

fun Activity.openAppInfo() =
    startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null)))

/** A round button with a 24 dp icon, or a larger one; [label] is for screen readers. */
fun Context.iconButton(icon: Int, label: String, color: Int, ink: Int, large: Boolean = false, onClick: () -> Unit) =
    ImageButton(this).apply {
        scaleType = ImageView.ScaleType.CENTER
        if (large) scaleType = ImageView.ScaleType.FIT_CENTER
        show(icon, label, color, ink)
        setOnClickListener { onClick() }
    }

fun ImageButton.show(icon: Int, label: String, color: Int, ink: Int) {
    setImageResource(icon)
    imageTintList = ColorStateList.valueOf(ink)
    contentDescription = label
    background = pressable(context.rounded(color, 100), ink)
}

/** Shows [lines] lines at most, and always the end of the text. */
class TailTextView(context: Context, lines: Int) : TextView(context) {
    init {
        maxLines = lines
    }

    override fun onDraw(canvas: Canvas) {
        val room = height - compoundPaddingTop - compoundPaddingBottom
        val end = maxOf(0, (layout?.height ?: 0) - room)
        if (scrollY != end) scrollTo(0, end)
        super.onDraw(canvas)
    }
}

/** A horizontal bar that follows the microphone level. */
class LevelView(context: Context, color: Int, track: Int) : View(context) {
    private val bar = Paint(Paint.ANTI_ALIAS_FLAG).apply { this.color = color }
    private val track = Paint(Paint.ANTI_ALIAS_FLAG).apply { this.color = track }
    private var level = 0f
    private var shown = 0f

    /** Moves to [level] over the next frames; 0 clears it. */
    fun show(level: Float) {
        this.level = level
        if (level == 0f) shown = 0f
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        // Rises fast, falls slowly.
        shown += (level - shown) * if (level > shown) 0.4f else 0.1f
        if (abs(level - shown) > 0.005f) postInvalidateOnAnimation()
        val h = height.toFloat()
        canvas.drawRoundRect(0f, 0f, width.toFloat(), h, h / 2, h / 2, track)
        if (shown > 0.01f) canvas.drawRoundRect(0f, 0f, maxOf(h, width * shown), h, h / 2, h / 2, bar)
    }
}
