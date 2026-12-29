package io.github.jumpy224.jumpbox

import android.app.Activity
import android.app.Dialog
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.ColorDrawable
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.os.Build
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.Window
import android.view.WindowInsets
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.Switch
import android.widget.TextView

/** The desktop's colours (common.css). */
class Palette(val light: Boolean) {
    val bg = Color.parseColor(if (light) "#f3f3f5" else "#1c1d20")
    val surface = Color.parseColor(if (light) "#ffffff" else "#2b2c31")
    val surface2 = Color.parseColor(if (light) "#e4e4e9" else "#34353b")
    val text = Color.parseColor(if (light) "#1d1e22" else "#e9e9ec")
    val muted = Color.parseColor(if (light) "#676873" else "#9b9ca4")
    val accent = Color.parseColor(if (light) "#15945a" else "#3ecf8e")
    val onAccent = Color.parseColor(if (light) "#ffffff" else "#062014")
    val bad = Color.parseColor(if (light) "#cf3a32" else "#e5534b")
    val private = Color.parseColor(if (light) "#7653e0" else "#9d7cf4")
    val ripple = if (light) 0x18000000 else 0x22ffffff
}

/** Small helpers so screens read as a list of what's on them. */
class Ui(val c: Context, val p: Palette) {
    fun dp(n: Number) = (n.toFloat() * c.resources.displayMetrics.density + .5f).toInt()

    fun round(color: Int, radius: Number, stroke: Int = 0): GradientDrawable = GradientDrawable().apply {
        setColor(color)
        cornerRadius = dp(radius).toFloat()
        if (stroke != 0) setStroke(dp(1.5), stroke)
    }

    fun press(back: Drawable? = null, radius: Number = 0): Drawable =
        RippleDrawable(ColorStateList.valueOf(p.ripple), back, back ?: round(Color.WHITE, radius))

    fun text(s: CharSequence, size: Number = 15, color: Int = p.text, bold: Boolean = false, lines: Int = 1) = TextView(c).apply {
        text = s
        textSize = size.toFloat()
        setTextColor(color)
        if (bold) typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
        if (lines > 0) {
            maxLines = lines
            ellipsize = TextUtils.TruncateAt.END
        }
    }

    fun icon(res: Int, color: Int = p.text) = ImageView(c).apply {
        setImageResource(res)
        imageTintList = ColorStateList.valueOf(color)
        scaleType = ImageView.ScaleType.CENTER_INSIDE
    }

    fun iconButton(res: Int, label: String, color: Int = p.text, click: () -> Unit) = icon(res, color).apply {
        contentDescription = label
        tooltipText = label
        background = press(radius = 22)
        setPadding(dp(10), dp(10), dp(10), dp(10))
        setOnClickListener { click() }
    }

    fun row(vararg views: View) = LinearLayout(c).apply {
        gravity = Gravity.CENTER_VERTICAL
        views.forEach { addView(it) }
    }

    fun column(vararg views: View) = LinearLayout(c).apply {
        orientation = LinearLayout.VERTICAL
        views.forEach { addView(it) }
    }

    fun button(label: String, primary: Boolean, click: () -> Unit) = text(label, 15, if (primary) p.onAccent else p.text, true).apply {
        gravity = Gravity.CENTER
        background = press(round(if (primary) p.accent else p.surface2, 12))
        setPadding(dp(18), dp(12), dp(18), dp(12))
        setOnClickListener { click() }
    }

    /** One tappable line of a menu or list. */
    fun item(icon: Drawable?, title: CharSequence, sub: String? = null, end: View? = null, click: () -> Unit): LinearLayout {
        val t = text(title, 15).apply { textDirection = View.TEXT_DIRECTION_LOCALE }
        val words = column(t)
        if (!sub.isNullOrEmpty()) words.addView(text(sub, 12.5, p.muted))
        return row().apply {
            if (icon != null) addView(ImageView(c).apply { setImageDrawable(icon) }, lp(24, 24).apply { marginEnd = dp(16) })
            addView(words, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            if (end != null) addView(end)
            minimumHeight = dp(52)
            setPadding(dp(18), dp(8), dp(12), dp(8))
            background = press()
            setOnClickListener { click() }
        }
    }

    fun drawable(res: Int, color: Int = p.text): Drawable = c.getDrawable(res)!!.mutate().apply { setTint(color) }

    fun toggle(title: String, sub: String?, on: Boolean, change: (Boolean) -> Unit): View {
        val s = Switch(c).apply { isChecked = on; isClickable = false; isFocusable = false; background = null }
        val states = arrayOf(intArrayOf(android.R.attr.state_checked), intArrayOf())
        s.thumbTintList = ColorStateList(states, intArrayOf(p.accent, p.muted))
        s.trackTintList = ColorStateList(states, intArrayOf(p.accent, p.muted))
        val r = item(null, title, null, s) { s.toggle(); change(s.isChecked) }
        if (sub != null) ((r.getChildAt(0)) as LinearLayout).addView(text(sub, 12.5, p.muted, lines = 0))
        r.contentDescription = title
        return r
    }

    fun heading(s: String) = text(s, 12.5, p.accent, true).apply { setPadding(dp(18), dp(20), dp(18), dp(6)) }

    fun note(s: String) = text(s, 13.5, p.muted, lines = 0).apply { setPadding(dp(18), dp(8), dp(18), dp(8)) }

    fun lp(w: Int, h: Int) = LinearLayout.LayoutParams(if (w < 0) w else dp(w), if (h < 0) h else dp(h))

    /** A sheet that slides up from the bottom, within reach of a thumb. */
    fun sheet(build: (Dialog, LinearLayout) -> Unit): Dialog {
        val d = Dialog(c)
        d.requestWindowFeature(Window.FEATURE_NO_TITLE)
        // Room for the navigation bar, measured from the main window: a dialog isn't reliably told
        // about it. Before Android 11 the sheet sits above the bar anyway.
        val bar = if (Build.VERSION.SDK_INT >= 30) (c as Activity).window.decorView.rootWindowInsets?.let { bars(it).bottom } ?: 0 else 0
        val body = column().apply { setPadding(0, dp(8), 0, dp(8) + bar) }
        val back = GradientDrawable().apply {
            setColor(p.surface)
            val r = dp(20).toFloat()
            cornerRadii = floatArrayOf(r, r, r, r, 0f, 0f, 0f, 0f)
        }
        val scroll = ScrollView(c).apply { addView(body); background = back; clipToOutline = true }
        build(d, body)
        d.setContentView(scroll, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        d.window?.apply {
            setBackgroundDrawable(ColorDrawable(Color.TRANSPARENT))
            setGravity(Gravity.BOTTOM)
            setLayout(minOf(c.resources.displayMetrics.widthPixels, dp(560)), WRAP_CONTENT)
            setWindowAnimations(android.R.style.Animation_InputMethod)
            setDimAmount(.5f)
            if (Build.VERSION.SDK_INT >= 30) {
                // Reach the bottom edge, behind the gesture bar.
                attributes = attributes.apply { fitInsetsTypes = 0 }
                setDecorFitsSystemWindows(false)
            }
            if (Build.VERSION.SDK_INT >= 29) isNavigationBarContrastEnforced = false
        }
        d.show()
        return d
    }

    class Bars(val top: Int, val bottom: Int, val left: Int, val right: Int)

    @Suppress("DEPRECATION")
    fun bars(i: WindowInsets, keyboard: Boolean = false): Bars {
        if (Build.VERSION.SDK_INT < 30) {
            return Bars(i.systemWindowInsetTop, i.systemWindowInsetBottom, i.systemWindowInsetLeft, i.systemWindowInsetRight)
        }
        var types = WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout()
        if (keyboard) types = types or WindowInsets.Type.ime()
        val b = i.getInsets(types)
        return Bars(b.top, b.bottom, b.left, b.right)
    }
}

fun ViewGroup.replace(v: View?) {
    removeAllViews()
    if (v != null) addView(v, ViewGroup.LayoutParams(MATCH_PARENT, MATCH_PARENT))
}
