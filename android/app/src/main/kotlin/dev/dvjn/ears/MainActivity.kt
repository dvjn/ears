package dev.dvjn.ears

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.view.Gravity
import android.view.View
import android.view.WindowInsets
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView

/** The app's window: dictating in it, and the settings. */
class MainActivity : Activity() {
    private lateinit var dictate: DictateView
    private lateinit var settings: SettingsView
    private lateinit var tabs: List<Pair<TextView, View>>
    private var tab = DICTATE

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val p = Palette(this)
        dictate = DictateView(this, p, ::askForMic) { open(SETTINGS) }
        settings = SettingsView(this, p)

        fun tab(label: String, index: Int) = TextView(this).apply {
            text = label
            textSize = 16f
            gravity = Gravity.CENTER
            setOnClickListener { open(index) }
        }
        tabs = listOf(tab("Dictate", DICTATE) to dictate, tab("Settings", SETTINGS) to settings)

        setContentView(
            LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                setBackgroundColor(p.bg)
                addView(
                    LinearLayout(context).apply {
                        setPadding(px(12), px(8), px(12), px(8))
                        for ((label, _) in tabs) addView(label, LinearLayout.LayoutParams(0, px(44), 1f))
                    },
                )
                addView(
                    FrameLayout(context).apply { for ((_, view) in tabs) addView(view) },
                    LinearLayout.LayoutParams(-1, 0, 1f),
                )
                // Android 15 and later draw the app behind the system bars.
                if (Build.VERSION.SDK_INT >= 30) {
                    setOnApplyWindowInsetsListener { v, insets ->
                        val bars = insets.getInsets(
                            WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime(),
                        )
                        v.setPadding(bars.left, bars.top, bars.right, bars.bottom)
                        WindowInsets.CONSUMED
                    }
                }
            },
        )
        open(savedInstanceState?.getInt("tab") ?: if (Prefs(this).transcriber == null) SETTINGS else DICTATE)
        if (savedInstanceState == null && intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY == 0) answer(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        answer(intent)
    }

    /** The user tapped the keyboard or the floating button, and something is missing. */
    private fun answer(intent: Intent) {
        when (intent.action) {
            ALLOW_MIC -> if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) askForMic()
            SET_UP -> open(SETTINGS)
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putInt("tab", tab)
    }

    override fun onResume() {
        super.onResume()
        settings.refresh()
    }

    override fun onStop() {
        // The microphone is only for while the app is on the screen.
        if (!isChangingConfigurations) dictate.stop()
        super.onStop()
    }

    override fun onDestroy() {
        dictate.detach()
        super.onDestroy()
    }

    override fun onRequestPermissionsResult(code: Int, permissions: Array<out String>, results: IntArray) {
        super.onRequestPermissionsResult(code, permissions, results)
        settings.refresh()
    }

    private fun open(index: Int) {
        tab = index
        val p = Palette(this)
        tabs.forEachIndexed { i, (label, view) ->
            val on = i == index
            view.visibility = if (on) View.VISIBLE else View.GONE
            label.isSelected = on
            label.setTextColor(if (on) p.text else p.dim)
            label.background = pressable(rounded(if (on) p.raised else p.bg, 10), p.text)
        }
    }

    private fun askForMic() = explain(
        "ears needs the microphone",
        "It hears what you dictate. ears listens only after you start a dictation, and stops when it ends.",
        "Continue",
    ) {
        // Once refused for good, Android doesn't ask again.
        val asked = getPreferences(MODE_PRIVATE)
        if (asked.getBoolean("asked_mic", false) && !shouldShowRequestPermissionRationale(Manifest.permission.RECORD_AUDIO)) {
            openAppInfo()
        } else {
            asked.edit().putBoolean("asked_mic", true).apply()
            requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), 1)
        }
    }

    companion object {
        const val ALLOW_MIC = "dev.dvjn.ears.ALLOW_MIC"
        const val SET_UP = "dev.dvjn.ears.SET_UP"
        private const val DICTATE = 0
        private const val SETTINGS = 1
    }
}
