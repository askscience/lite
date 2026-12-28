package eu.liteaura.phone

import android.animation.ValueAnimator
import android.annotation.SuppressLint
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Color
import android.graphics.Outline
import android.graphics.Rect
import android.graphics.SurfaceTexture
import android.graphics.drawable.GradientDrawable
import android.os.Handler
import android.os.Looper
import android.text.InputType
import android.util.Log
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.Surface
import android.view.TextureView
import android.view.View
import android.view.ViewOutlineProvider
import android.view.animation.PathInterpolator
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout
import java.io.File
import java.util.Locale
import kotlin.concurrent.thread

/** The Rust side: native/src/window.rs. */
object Window {
    init { System.loadLibrary("litephone") }

    fun interface Listener { fun news(what: String, text: String) }

    @JvmStatic external fun open(path: String, listener: Listener): Long
    @JvmStatic external fun close(at: Long)
    @JvmStatic external fun env(at: Long, files: String, assets: String): Array<String>?
    @JvmStatic external fun surface(at: Long, surface: Surface?)
    @JvmStatic external fun size(at: Long, w: Int, h: Int, scale: Float, hz: Float)
    @JvmStatic external fun finger(at: Long, what: Int, id: Int, x: Float, y: Float)
    @JvmStatic external fun key(at: Long, code: Int, ctrl: Boolean, shift: Boolean)
    @JvmStatic external fun tell(at: Long, what: String, text: String)
}

/**
 * One of Lite's own apps on the whole screen: its program, the same as on a computer, runs
 * beside this app and draws here. It grows out of the widget that opened it, and goes
 * back into it.
 */
@SuppressLint("ViewConstructor")
class AppView(private val at: Context, private val name: String, ground: Int, private val tinted: (Boolean) -> Unit, private val ended: () -> Unit) : FrameLayout(at), TextureView.SurfaceTextureListener {
    private val main = Handler(Looper.getMainLooper())
    private var window = 0L
    private var program: Process? = null
    private var surface: Surface? = null
    private val glass = Glass()
    /** The widget it came from, how far it has grown from it, and its picture. */
    private var from = Rect()
    private var grown = 0f
    private var grow: ValueAnimator? = null
    private var leaving = false
    private val clipboard = at.getSystemService(ClipboardManager::class.java)
    private val clip = ClipboardManager.OnPrimaryClipChangedListener { offer() }
    private val born = System.nanoTime()

    init {
        setBackgroundColor(ground)
        glass.alpha = 0f
        glass.isOpaque = true
        glass.surfaceTextureListener = this
        addView(glass, LayoutParams(-1, -1))
        clipToOutline = true
        outlineProvider = object : ViewOutlineProvider() {
            // In this view's own size, before it is scaled: the widget's shape at first.
            override fun getOutline(v: View, o: Outline) {
                val k = maxOf(scaleX, .01f)
                val h = (from.height() + (height - from.height()) * grown) / k
                o.setRoundRect(0, 0, width, h.toInt(), 22 * resources.displayMetrics.density * (1 - grown) / k)
            }
        }
    }

    /** Starts the program, and grows out of `widget` (in the parent's pixels). */
    fun open(widget: Rect, vararg args: String) {
        from = widget
        val files = at.filesDir
        val assets = Assets.ready(at)
        window = Window.open(File(files, "run/window-$name").path) { what, text -> main.post { hear(what, text) } }
        if (window == 0L) return ended()
        offer()
        clipboard.addPrimaryClipChangedListener(clip)
        val run = ProcessBuilder(File(at.applicationInfo.nativeLibraryDir, "lib${name.replace('-', '_')}.so").path, *args).directory(files).redirectErrorStream(true)
        Window.env(window, files.path, assets.path)?.forEach { run.environment()[it.substringBefore('=')] = it.substringAfter('=') }
        run.environment()["LANG"] = Locale.getDefault().run { "${language}_$country.UTF-8" }
        program = runCatching { run.start() }.onFailure { Log.e(name, "does not start", it) }.getOrNull() ?: return ended()
        thread(name = "$name says") { runCatching { program?.inputStream?.bufferedReader()?.forEachLine { Log.i(name, it) } } }
        go(1f) {}
    }

    private fun hear(what: String, text: String) {
        if (window == 0L) return
        when (what) {
            "shown" -> {
                Log.i(name, "first picture after ${(System.nanoTime() - born) / 1_000_000} ms")
                glass.animate().alpha(1f).setDuration(120)
            }
            // The picture goes on under the clock and the gesture bar.
            "edges" -> text.split(' ').map(Color::parseColor).let { c ->
                background = GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM, c.toIntArray())
                tinted(Color.luminance(c[0]) < .4f)
            }
            "write" -> glass.write(true)
            "read" -> glass.write(false)
            "copied" -> clipboard.setPrimaryClip(ClipData.newPlainText(null, text))
            "paste" -> Window.tell(window, "paste", clipboard.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(at)?.toString().orEmpty())
            "gone" -> leave()
        }
    }

    private fun offer() { if (window != 0L) Window.tell(window, if (clipboard.hasPrimaryClip()) "clip" else "noclip", "") }

    fun back() { if (!leaving && window != 0L) Window.tell(window, "back", "") }

    fun seen(on: Boolean) { if (window != 0L) Window.tell(window, if (on) "seen" else "unseen", "") }

    /** Back into the widget; the program has ended or ends now. */
    private fun leave() {
        if (leaving) return
        leaving = true
        glass.write(false)
        go(0f) { stop(); ended() }
    }

    fun stop() {
        grow?.cancel()
        clipboard.removePrimaryClipChangedListener(clip)
        if (window != 0L) Window.close(window)
        window = 0
        surface?.release()
        surface = null
        // It ends when its window is gone; one that does not is stopped.
        program?.let { p -> thread { if (!p.waitFor(3, java.util.concurrent.TimeUnit.SECONDS)) p.destroyForcibly() } }
        program = null
    }

    private fun go(to: Float, then: () -> Unit) {
        grow?.cancel()
        grow = ValueAnimator.ofFloat(grown, to).apply {
            duration = 340
            interpolator = PathInterpolator(.2f, .9f, .2f, 1f)
            addUpdateListener { place(it.animatedValue as Float) }
            addListener(object : android.animation.AnimatorListenerAdapter() {
                private var cut = false
                override fun onAnimationCancel(a: android.animation.Animator) { cut = true }
                override fun onAnimationEnd(a: android.animation.Animator) { if (!cut) then() }
            })
            start()
        }
        place(grown)
    }

    private fun place(g: Float) {
        grown = g
        val w = (width.takeIf { it > 0 } ?: (parent as View).width).toFloat()
        val k = (from.width() + (w - from.width()) * g) / w
        pivotX = 0f
        pivotY = 0f
        scaleX = k
        scaleY = k
        translationX = from.left * (1 - g)
        translationY = from.top * (1 - g)
        // Going back, the widget's own words come through at the end.
        if (leaving) alpha = minOf(1f, g / .35f)
        // What is behind steps back a little.
        (parent as? android.view.ViewGroup)?.getChildAt(0)?.takeIf { it !== this }?.apply { alpha = 1 - .7f * g; scaleX = 1 - .06f * g; scaleY = scaleX }
        invalidateOutline()
    }

    // ---------- the picture ----------

    override fun onSurfaceTextureAvailable(t: SurfaceTexture, w: Int, h: Int) {
        surface = Surface(t)
        if (window == 0L) return
        Window.surface(window, surface)
        onSurfaceTextureSizeChanged(t, w, h)
    }

    override fun onSurfaceTextureSizeChanged(t: SurfaceTexture, w: Int, h: Int) {
        @Suppress("DEPRECATION") // `display` needs Android 11.
        if (window != 0L) Window.size(window, w, h, resources.displayMetrics.density, at.getSystemService(android.view.WindowManager::class.java).defaultDisplay.refreshRate)
    }

    override fun onSurfaceTextureDestroyed(t: SurfaceTexture): Boolean {
        if (window != 0L) Window.surface(window, null)
        surface?.release()
        surface = null
        return true
    }

    override fun onSurfaceTextureUpdated(t: SurfaceTexture) {}

    /** The picture, the fingers on it and what is typed. */
    private inner class Glass : TextureView(at) {
        private var writing = false
        /** What was typed last, for the keyboard's own ideas (a capital after a full stop). */
        private val tail = StringBuilder()

        init {
            isFocusable = true
            isFocusableInTouchMode = true
        }

        @SuppressLint("ClickableViewAccessibility")
        override fun onTouchEvent(e: MotionEvent): Boolean {
            if (window == 0L || leaving) return false
            val i = e.actionIndex
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                    if (e.actionMasked == MotionEvent.ACTION_DOWN && tail.isNotEmpty()) {
                        // The cursor may be elsewhere now: the keyboard starts afresh.
                        tail.clear()
                        at.getSystemService(InputMethodManager::class.java).restartInput(this)
                    }
                    Window.finger(window, 0, e.getPointerId(i), e.getX(i), e.getY(i))
                }
                MotionEvent.ACTION_MOVE -> for (n in 0 until e.pointerCount) Window.finger(window, 1, e.getPointerId(n), e.getX(n), e.getY(n))
                MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> Window.finger(window, 2, e.getPointerId(i), e.getX(i), e.getY(i))
                MotionEvent.ACTION_CANCEL -> Window.finger(window, 3, 0, 0f, 0f)
            }
            return true
        }

        fun write(on: Boolean) {
            val m = at.getSystemService(InputMethodManager::class.java)
            writing = on
            if (on) {
                requestFocus()
                m.showSoftInput(this, 0)
            } else m.hideSoftInputFromWindow(windowToken, 0)
        }

        override fun onCheckIsTextEditor() = writing

        override fun onCreateInputConnection(out: EditorInfo): InputConnection? {
            if (!writing) return null
            out.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE or InputType.TYPE_TEXT_FLAG_CAP_SENTENCES or InputType.TYPE_TEXT_FLAG_AUTO_CORRECT
            out.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_ACTION_NONE
            out.initialCapsMode = android.text.TextUtils.CAP_MODE_SENTENCES
            return Typing()
        }

        override fun onKeyDown(code: Int, e: KeyEvent) = press(code, e) || super.onKeyDown(code, e)

        private fun press(code: Int, e: KeyEvent): Boolean {
            if (window == 0L) return false
            val key = KEYS[code]
            when {
                key != null -> Window.key(window, key, e.isCtrlPressed, e.isShiftPressed)
                e.isCtrlPressed && code in KeyEvent.KEYCODE_A..KeyEvent.KEYCODE_Z -> Window.key(window, LETTERS[code - KeyEvent.KEYCODE_A], true, e.isShiftPressed)
                e.unicodeChar > 31 -> Window.tell(window, "text", String(Character.toChars(e.unicodeChar)))
                else -> return false
            }
            return true
        }

        /** The keyboard writes into nothing here: what it does becomes keys for the app. */
        private inner class Typing : BaseInputConnection(this, false) {
            /** The word being made, already in the app. */
            private var word = ""

            /** Turns the word there into `to`, typing only what differs. */
            private fun turn(to: String) {
                if (window == 0L) return
                var same = word.commonPrefixWith(to).length
                // Never between the halves of one character.
                if (same > 0 && Character.isHighSurrogate(word[same - 1])) same--
                erase(word.substring(same))
                val new = to.substring(same)
                if (new.isNotEmpty()) {
                    Window.tell(window, "text", new)
                    tail.append(new)
                    if (tail.length > 400) tail.delete(0, tail.length - 200)
                }
            }

            private fun erase(what: String) {
                repeat(what.codePointCount(0, what.length)) { Window.key(window, BACKSPACE, false, false) }
                tail.setLength(maxOf(0, tail.length - what.length))
            }

            override fun setComposingText(t: CharSequence, at: Int): Boolean { turn(t.toString()); word = t.toString(); return true }
            override fun commitText(t: CharSequence, at: Int): Boolean { turn(t.toString()); word = ""; return true }
            override fun finishComposingText(): Boolean { word = ""; return true }

            /** A word typed before is taken up again, to go on with it. */
            override fun setComposingRegion(a: Int, b: Int): Boolean {
                val (from, to) = minOf(a, b) to maxOf(a, b)
                if (to != tail.length || from !in 0..to) return false
                word = tail.substring(from)
                return true
            }

            override fun deleteSurroundingText(before: Int, after: Int): Boolean {
                if (window == 0L) return false
                val gone = tail.takeLast(before).toString()
                erase(gone)
                repeat(before - gone.length) { Window.key(window, BACKSPACE, false, false) }
                repeat(after) { Window.key(window, DELETE, false, false) }
                word = ""
                return true
            }

            override fun deleteSurroundingTextInCodePoints(before: Int, after: Int) = deleteSurroundingText(before, after)
            override fun getTextBeforeCursor(n: Int, flags: Int): CharSequence = tail.takeLast(n).toString()
            override fun getTextAfterCursor(n: Int, flags: Int): CharSequence = ""
            override fun getCursorCapsMode(modes: Int) = android.text.TextUtils.getCapsMode(tail, tail.length, modes)

            override fun getExtractedText(r: android.view.inputmethod.ExtractedTextRequest?, flags: Int) = android.view.inputmethod.ExtractedText().apply {
                text = tail.toString()
                selectionStart = tail.length
                selectionEnd = tail.length
            }

            override fun sendKeyEvent(e: KeyEvent): Boolean {
                if (e.action == KeyEvent.ACTION_DOWN) {
                    if (e.keyCode == KeyEvent.KEYCODE_DEL && tail.isNotEmpty()) tail.setLength(tail.length - 1)
                    if (e.keyCode == KeyEvent.KEYCODE_ENTER) tail.append('\n')
                    word = ""
                    press(e.keyCode, e)
                }
                return true
            }
        }
    }

    private companion object {
        const val BACKSPACE = 14
        const val DELETE = 111
        /** Android's keys and Linux's. */
        val KEYS = mapOf(
            KeyEvent.KEYCODE_DEL to BACKSPACE, KeyEvent.KEYCODE_FORWARD_DEL to DELETE, KeyEvent.KEYCODE_ENTER to 28, KeyEvent.KEYCODE_TAB to 15, KeyEvent.KEYCODE_ESCAPE to 1,
            KeyEvent.KEYCODE_DPAD_UP to 103, KeyEvent.KEYCODE_DPAD_DOWN to 108, KeyEvent.KEYCODE_DPAD_LEFT to 105, KeyEvent.KEYCODE_DPAD_RIGHT to 106,
            KeyEvent.KEYCODE_MOVE_HOME to 102, KeyEvent.KEYCODE_MOVE_END to 107, KeyEvent.KEYCODE_PAGE_UP to 104, KeyEvent.KEYCODE_PAGE_DOWN to 109,
        )
        val LETTERS = intArrayOf(30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45, 21, 44)
    }
}

/** What Lite's apps read beside their program: icons, fonts, languages. */
object Assets {
    /** Their folder, unpacked again after each update. */
    @Synchronized
    fun ready(at: Context): File {
        val to = File(at.filesDir, "lite")
        val mark = File(to, "from")
        @Suppress("DEPRECATION") // The typed one needs Android 13.
        val now = at.packageManager.getPackageInfo(at.packageName, 0).lastUpdateTime.toString()
        for (d in listOf("home/.config", "home/.local/share", "home/.cache", "run/lite")) File(at.filesDir, d).mkdirs()
        if (runCatching { mark.readText() }.getOrNull() == now) return to
        to.deleteRecursively()
        copy(at, "lite", to)
        // The phone's fonts, for the scripts and the emoji Roboto lacks.
        val fonts = File(at.filesDir, "home/.local/share/fonts")
        if (!fonts.exists()) runCatching { android.system.Os.symlink("/system/fonts", fonts.path) }
        mark.writeText(now)
        return to
    }

    private fun copy(at: Context, from: String, to: File) {
        val all = at.assets.list(from).orEmpty()
        if (all.isEmpty()) at.assets.open(from).use { i -> to.outputStream().use(i::copyTo) }
        else { to.mkdirs(); all.forEach { copy(at, "$from/$it", File(to, it)) } }
    }
}

/** What the widget of Notes shows, from the app's own database, which it only reads. */
object Notes {
    fun last(at: Context): Pair<String, String>? = runCatching {
        val f = File(at.filesDir, "home/.local/share/lite/notes/notes.db")
        if (!f.exists()) return null
        android.database.sqlite.SQLiteDatabase.openDatabase(f.path, null, android.database.sqlite.SQLiteDatabase.OPEN_READWRITE or android.database.sqlite.SQLiteDatabase.ENABLE_WRITE_AHEAD_LOGGING).use { d ->
            d.rawQuery("SELECT title, body FROM notes WHERE trashed_at IS NULL AND archived = 0 ORDER BY pinned DESC, updated_at DESC LIMIT 1", null).use { c ->
                if (!c.moveToFirst()) return null
                val lines = c.getString(1).lines().map { it.trimStart('#', ' ') }.filter(String::isNotBlank)
                val title = c.getString(0).ifBlank { lines.firstOrNull().orEmpty() }
                title to lines.dropWhile { it == title }.joinToString("\n") { it.replace("- [ ]", "\u25CB").replace("- [x]", "\u25CF") }
            }
        }
    }.onFailure { Log.w("lite", "notes", it) }.getOrNull()
}
