package eu.liteaura.phone

import android.content.Context
import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Outline
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.content.res.ColorStateList
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.ViewOutlineProvider
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import kotlin.math.cos
import kotlin.math.pow
import kotlin.math.sin

/** The colours, all from one hue (the wallpaper's), and the few controls of the app. */
class Look(val at: Context, val hue: Float) {
    val dark = at.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES
    val page = if (dark) oklch(.215f, .044f) else oklch(.972f, .014f)
    val tone = if (dark) oklch(.31f, .078f) else oklch(.895f, .058f)
    val text = if (dark) oklch(.96f, .008f) else oklch(.24f, .02f)
    val muted = if (dark) oklch(.77f, .037f) else oklch(.47f, .04f)
    val accent = if (dark) oklch(.82f, .107f) else oklch(.5f, .135f)
    val on = if (dark) oklch(.2f, .03f) else Color.WHITE
    val soft = if (dark) 0x13FFFFFF else 0x0E000000
    val soft2 = if (dark) 0x21FFFFFF else 0x1A000000

    private fun oklch(l: Float, c: Float): Int {
        val h = Math.toRadians(hue.toDouble())
        val (a, b) = c * cos(h) to c * sin(h)
        val x = (l + .3963377774 * a + .2158037573 * b).pow(3)
        val y = (l - .1055613458 * a - .0638541728 * b).pow(3)
        val z = (l - .0894841775 * a - 1.2914855480 * b).pow(3)
        fun to(v: Double): Int {
            val s = if (v <= .0031308) 12.92 * v else 1.055 * v.coerceAtLeast(0.0).pow(1 / 2.4) - .055
            return (s * 255 + .5).toInt().coerceIn(0, 255)
        }
        return Color.rgb(
            to(4.0767416621 * x - 3.3077115913 * y + .2309699292 * z),
            to(-1.2684380046 * x + 2.6097574011 * y - .3413193965 * z),
            to(-.0041960863 * x - .7034186147 * y + 1.7076147010 * z),
        )
    }

    fun dp(n: Number) = (n.toFloat() * at.resources.displayMetrics.density + .5f).toInt()

    /** What to leave at the sides so that a column on a wide screen stays easy to read. */
    fun side(least: Number) = maxOf(dp(least), (at.resources.displayMetrics.widthPixels - dp(680)) / 2)

    fun shape(color: Int, radius: Number) = GradientDrawable().apply { setColor(color); cornerRadius = dp(radius).toFloat() }

    private fun pressed(color: Int, radius: Number) =
        RippleDrawable(ColorStateList.valueOf(muted and 0xFFFFFF or 0x40000000), shape(color, radius), shape(Color.WHITE, radius))

    fun column(gap: Number = 0, vararg all: View) = box(LinearLayout.VERTICAL, gap, all)
    fun row(gap: Number = 0, vararg all: View) = box(LinearLayout.HORIZONTAL, gap, all).apply { gravity = Gravity.CENTER_VERTICAL }

    private fun box(way: Int, gap: Number, all: Array<out View>) = LinearLayout(at).apply {
        orientation = way
        if (dp(gap) > 0) {
            dividerDrawable = GradientDrawable().apply { setSize(dp(gap), dp(gap)); setColor(0) }
            showDividers = LinearLayout.SHOW_DIVIDER_MIDDLE
        }
        all.forEach { addView(it, it.layoutParams ?: LinearLayout.LayoutParams(if (way == LinearLayout.VERTICAL) -1 else WRAP_CONTENT, WRAP_CONTENT)) }
    }

    fun words(s: CharSequence, size: Number, color: Int = text, weight: Int = 400, lines: Int = 0) = TextView(at).apply {
        text = s
        textSize = size.toFloat()
        setTextColor(color)
        typeface = weighted(weight)
        if (size.toFloat() >= 24) letterSpacing = -.02f
        if (lines > 0) { maxLines = lines; ellipsize = TextUtils.TruncateAt.END }
    }

    fun weighted(weight: Int): Typeface = when {
        android.os.Build.VERSION.SDK_INT >= 28 -> Typeface.create(Typeface.DEFAULT, weight, false)
        weight >= 600 -> Typeface.DEFAULT_BOLD
        weight < 400 -> Typeface.create("sans-serif-light", Typeface.NORMAL)
        else -> Typeface.DEFAULT
    }

    fun icon(which: Int, size: Number = 22, color: Int = text) = ImageView(at).apply {
        setImageResource(which)
        imageTintList = ColorStateList.valueOf(color)
        layoutParams = LinearLayout.LayoutParams(dp(size), dp(size))
    }

    /** The one main button of a page. */
    fun key(label: Int, icon: Int, run: () -> Unit) = row(9, icon(icon, 22, on), words(at.getString(label), 16, on, 700, 1)).apply {
        gravity = Gravity.CENTER
        minimumHeight = dp(54)
        setPadding(dp(20), 0, dp(20), 0)
        background = pressed(accent, 27)
        contentDescription = at.getString(label)
        setOnClickListener { run() }
    }

    /** A round button with only an icon; what it does is read aloud. */
    fun round(label: Int, icon: Int, back: Int = soft2, color: Int = text, size: Number = 46, run: () -> Unit) = ImageView(at).apply {
        setImageResource(icon)
        imageTintList = ColorStateList.valueOf(color)
        val pad = (dp(size) - dp(22)) / 2
        setPadding(pad, pad, pad, pad)
        background = pressed(back, size.toFloat() / 2)
        contentDescription = at.getString(label)
        layoutParams = LinearLayout.LayoutParams(dp(size), dp(size))
        setOnClickListener { run() }
    }

    fun quiet(label: Int, run: () -> Unit) = words(at.getString(label), 15, muted, 500).apply {
        gravity = Gravity.CENTER
        minHeight = dp(48)
        background = pressed(0, 24)
        setPadding(dp(18), 0, dp(18), 0)
        setOnClickListener { run() }
    }

    fun switch(name: Int, on: Boolean, change: (Boolean) -> Unit) = android.widget.Switch(at).apply {
        fun side(color: Int) = shape(color, 13.5f).apply { setSize(dp(46), dp(27)) }
        trackDrawable = android.graphics.drawable.StateListDrawable().apply { addState(intArrayOf(android.R.attr.state_checked), side(accent)); addState(intArrayOf(), side(soft2)) }
        thumbDrawable = android.graphics.drawable.InsetDrawable(shape(Color.WHITE, 10.5f).apply { setSize(dp(21), dp(21)) }, dp(3))
        trackTintList = null
        thumbTintList = null
        switchMinWidth = dp(46)
        showText = false
        background = null
        contentDescription = at.getString(name)
        isChecked = on
        setOnCheckedChangeListener { _, v -> change(v) }
    }

    /** A small button of a card. */
    fun pill(label: CharSequence, main: Boolean, run: () -> Unit) = words(label, 15, if (main) on else text, 600).apply {
        gravity = Gravity.CENTER
        minHeight = dp(44)
        background = pressed(if (main) accent else soft2, 22)
        setPadding(dp(18), dp(6), dp(18), dp(6))
        setOnClickListener { run() }
    }

    fun card(vararg all: View, gap: Number = 12) = column(gap, *all).apply {
        background = shape(soft, 20)
        setPadding(dp(16), dp(14), dp(16), dp(14))
    }

    fun picture(b: Bitmap?, size: Number, radius: Number) = ImageView(at).apply {
        scaleType = ImageView.ScaleType.CENTER_CROP
        if (b != null) setImageBitmap(b) else setBackgroundColor(soft2)
        rounded(this, radius)
        layoutParams = LinearLayout.LayoutParams(dp(size), dp(size))
    }

    fun rounded(v: View, radius: Number) {
        v.clipToOutline = true
        v.outlineProvider = object : ViewOutlineProvider() {
            override fun getOutline(v: View, o: Outline) = o.setRoundRect(0, 0, v.width, v.height, dp(radius).toFloat())
        }
    }

    companion object {
        const val HUE = 222f

        /** The hue most of a picture has, weighed by how strong it is. */
        fun hueOf(b: Bitmap): Float {
            val s = Bitmap.createScaledBitmap(b, 24, 16, true)
            var (x, y) = 0.0 to 0.0
            val hsv = FloatArray(3)
            for (i in 0 until 24 * 16) {
                Color.colorToHSV(s.getPixel(i % 24, i / 24), hsv)
                val w = (hsv[1] * hsv[2]).toDouble()
                val h = Math.toRadians(hsv[0].toDouble())
                x += cos(h) * w
                y += sin(h) * w
            }
            if (Math.hypot(x, y) < 8) return HUE
            // From the wheel of HSV to that of OKLCH, near enough for a tint.
            val h = ((Math.toDegrees(Math.atan2(y, x)) + 360) % 360).toFloat()
            val from = floatArrayOf(0f, 60f, 120f, 180f, 240f, 300f, 360f)
            val to = floatArrayOf(29f, 110f, 142f, 195f, 264f, 328f, 389f)
            val i = (h / 60).toInt().coerceIn(0, 5)
            return (to[i] + (to[i + 1] - to[i]) * (h - from[i]) / 60) % 360
        }
    }
}

fun <T : View> T.wide(weight: Float = 1f): T = apply { layoutParams = LinearLayout.LayoutParams(0, WRAP_CONTENT, weight) }
