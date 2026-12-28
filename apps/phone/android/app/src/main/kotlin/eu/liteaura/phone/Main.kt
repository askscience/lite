package eu.liteaura.phone

import android.Manifest
import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.text.format.DateUtils
import android.text.format.Formatter
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.Toast
import org.json.JSONObject

/** The app: connecting to a computer, the computer's page, its chat. */
class Main : Activity() {
    val link get() = (application as App).link
    private enum class Page { HOME, SCAN, WRITE, CHAT }

    private lateinit var root: FrameLayout
    private lateinit var look: Look
    private var page = Page.HOME
    private var chat: ChatPage? = null
    private var question: JSONObject? = null
    private var said = ""
    private var progress: JSONObject? = null
    /** Shared with this app, to send as soon as there is a computer. */
    private var shared = listOf<Uri>()
    private var photo: Uri? = null
    private var bars = intArrayOf(0, 0, 0, 0)
    /** The foot without the keyboard. */
    private var foot = 0
    private var topDark = false
    /** Lite's own app that is open, over the page. */
    private var app: AppView? = null

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        root = FrameLayout(this)
        root.setOnApplyWindowInsetsListener { _, i ->
            bars = if (Build.VERSION.SDK_INT >= 30) {
                val b = i.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime())
                foot = i.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout()).bottom
                intArrayOf(b.left, b.top, b.right, b.bottom)
            } else @Suppress("DEPRECATION") intArrayOf(i.systemWindowInsetLeft, i.systemWindowInsetTop, i.systemWindowInsetRight, i.systemWindowInsetBottom).also { foot = i.stableInsetBottom }
            pad()
            i
        }
        if (Build.VERSION.SDK_INT >= 30) window.setDecorFitsSystemWindows(false)
        else @Suppress("DEPRECATION") { root.systemUiVisibility = View.SYSTEM_UI_FLAG_LAYOUT_STABLE or View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN or View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION }
        setContentView(root)
        if (Build.VERSION.SDK_INT >= 33) onBackInvokedDispatcher.registerOnBackInvokedCallback(android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT, ::back)
        photo = state?.getString("photo")?.let(Uri::parse)
        dress()
        if (state == null) take(intent)
        if (state?.getBoolean("chat") == true) page = Page.CHAT
        draw()
    }

    override fun onSaveInstanceState(s: Bundle) {
        super.onSaveInstanceState(s)
        s.putBoolean("chat", page == Page.CHAT)
        s.putString("photo", photo?.toString())
    }

    /** The colours, from the wallpaper and the phone's light or dark. */
    private fun dress() {
        look = Look(this, link.wallpaper?.let(Look::hueOf) ?: Look.HUE)
        root.setBackgroundColor(look.page)
        chat = null
        topDark = link.wallpaper?.let { w -> Color.luminance(Bitmap.createScaledBitmap(Bitmap.createBitmap(w, 0, 0, w.width, maxOf(1, w.height / 6)), 1, 1, true).getPixel(0, 0)) < .35f } == true
    }

    /** The clock at the top is dark on what is light: the page, or the wallpaper under it. */
    private fun bars(onWallpaper: Boolean) {
        if (Build.VERSION.SDK_INT < 30) return
        val (top, foot) = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS to WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
        val topLight = if (onWallpaper && link.wallpaper != null) !topDark else !look.dark
        window.insetsController?.setSystemBarsAppearance((if (topLight) top else 0) or (if (look.dark) 0 else foot), top or foot)
    }

    override fun onConfigurationChanged(c: Configuration) {
        super.onConfigurationChanged(c)
        dress()
        draw()
    }

    override fun onNewIntent(i: Intent) {
        super.onNewIntent(i)
        take(i)
        draw()
    }

    override fun onStart() {
        super.onStart()
        link.hear = ::hear
        link.noted = { if (page != Page.CHAT) draw() }
        link.seen(true)
        app?.seen(true)
        draw()
    }

    override fun onStop() {
        super.onStop()
        link.hear = null
        link.noted = null
        link.seen(false)
        app?.seen(false)
        if (page == Page.SCAN) page = Page.HOME
    }

    override fun onDestroy() {
        super.onDestroy()
        app?.stop()
    }

    @Suppress("DEPRECATION") // The typed ones need Android 13.
    private fun take(i: Intent) {
        when (i.action) {
            Intent.ACTION_VIEW -> i.dataString?.let(::join)
            Intent.ACTION_SEND -> shared = listOfNotNull(i.getParcelableExtra(Intent.EXTRA_STREAM))
            Intent.ACTION_SEND_MULTIPLE -> shared = i.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty()
        }
        sendShared()
    }

    /** Only what another app really gave: never this app's own files. */
    private fun sendShared() {
        val to = link.computers.firstOrNull() ?: return
        shared.filter { it.scheme == "content" && it.authority != packageName }.forEach { link.send(to, it) }
        shared = listOf()
    }

    private fun join(text: String) {
        page = Page.HOME
        said = getString(R.string.looking)
        link.ask("join", "link" to text)
    }

    private fun hear(n: JSONObject) {
        when (n.getString("is")) {
            "devices" -> sendShared()
            "question" -> { question = n; said = "" }
            "paired" -> { question = null; said = ""; page = Page.HOME }
            "unpaired" -> { question = null; said = getString(R.string.unpaired) }
            "progress" -> progress = n
            "sent", "got" -> progress = null
            "unsent" -> {
                progress = null
                say(when (n.getString("why")) {
                    "away" -> R.string.away
                    "forgotten" -> R.string.forgotten
                    "unkept" -> R.string.unkept
                    "unread" -> R.string.unread
                    else -> R.string.lost
                })
            }
            "silent" -> if (n.getString("why") == "forgotten") said = getString(R.string.forgotten)
            "talking" -> said = ""
            "down" -> said = n.getString("why")
            "said" -> if (n.getJSONObject("what").optString("is") == "wallpaper") { dress(); return draw() }
        }
        if (page == Page.CHAT) chat?.hear(n) else if (n.getString("is") != "said" || n.getJSONObject("what").optString("for") == "pc") draw()
    }

    fun say(what: Int) = Toast.makeText(this, what, Toast.LENGTH_LONG).show()

    fun sure(what: Int, yes: Int, run: () -> Unit) {
        AlertDialog.Builder(this).setMessage(what).setPositiveButton(yes) { _, _ -> run() }.setNegativeButton(R.string.cancel, null).show()
    }

    fun back() {
        app?.let { return it.back() }
        if (page == Page.CHAT && chat?.back() == true) return
        getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(root.windowToken, 0)
        if (page == Page.HOME) finish() else { page = Page.HOME; draw() }
    }

    @Deprecated("The new way needs Android 13")
    override fun onBackPressed() = back()

    // ---------- pages ----------

    /** Not under an app that is open: when it closes ([open]). */
    private fun draw() { if (app == null) lay() }

    private fun lay() {
        val pc = link.computers.firstOrNull()
        val keeps = (root.getChildAt(0) as? ScrollView)?.scrollY ?: 0
        val v = when {
            question != null -> number(question!!)
            page == Page.SCAN -> scanner()
            page == Page.WRITE -> write()
            pc == null -> start()
            page == Page.CHAT -> (chat ?: ChatPage(this, look, link.chat).also { chat = it }).view
            else -> home(pc)
        }
        if (root.getChildAt(0) !== v) {
            root.getChildAt(0)?.takeIf { it !== app }?.let(root::removeView)
            root.addView(v, 0, FrameLayout.LayoutParams(-1, -1))
        }
        pad()
        if (app == null) root.post { bars(v.tag == "home") }
        // Where it was, before it is ever seen elsewhere.
        if (v is ScrollView && keeps > 0) v.viewTreeObserver.addOnPreDrawListener(object : android.view.ViewTreeObserver.OnPreDrawListener {
            override fun onPreDraw(): Boolean {
                v.viewTreeObserver.removeOnPreDrawListener(this)
                v.scrollTo(0, keeps)
                return true
            }
        })
    }

    private fun pad() {
        app?.setPadding(bars[0], bars[1], bars[2], bars[3])
        val v = root.getChildAt(0) ?: return
        // The home's picture goes under the bar at the top.
        // (The keyboard is of the app over it, or of nobody there.)
        v.setPadding(bars[0], if (v.tag == "home") 0 else bars[1], bars[2], if (app != null || v.tag == "home") foot else bars[3])
        (v as? ScrollView)?.clipToPadding = false
    }

    /** A page with one thing in the middle, lit from behind. */
    private fun middle(vararg all: View) = ScrollView(this).apply {
        isFillViewport = true
        background = GradientDrawable().apply { gradientType = GradientDrawable.RADIAL_GRADIENT; colors = intArrayOf(look.tone, look.page); setGradientCenter(.5f, .3f); gradientRadius = look.dp(380).toFloat() }
        addView(look.column(14, *all).apply {
            gravity = Gravity.CENTER
            setPadding(look.dp(34), look.dp(24), look.dp(34), look.dp(24))
            for (i in 0 until childCount) getChildAt(i).let { c -> if ((c.layoutParams as LinearLayout.LayoutParams).width == -1) c.layoutParams = LinearLayout.LayoutParams(minOf(look.dp(420), resources.displayMetrics.widthPixels - look.dp(68)), WRAP_CONTENT) }
        })
    }

    private fun centered(s: CharSequence, size: Number, color: Int = look.text, weight: Int = 400) = look.words(s, size, color, weight).apply { gravity = Gravity.CENTER }

    private fun start(): View {
        val waits = said == getString(R.string.looking)
        return middle(
            look.icon(R.drawable.logo, 104, look.text), centered(getString(R.string.start), 30, look.text, 700),
            centered(said.ifEmpty { getString(R.string.startHow) }, 16, look.muted),
            if (waits) ProgressBar(this).apply { indeterminateTintList = android.content.res.ColorStateList.valueOf(look.accent) } else look.key(R.string.scan, R.drawable.ic_camera) { scan() },
            if (waits) look.quiet(R.string.cancel) { said = ""; link.ask("cancel"); draw() } else look.quiet(R.string.write) { page = Page.WRITE; draw() },
            note())
    }

    private fun write(): View {
        val f = ChatPage(this, look, link.chat).field("ABCD-EFGH-JKLM", false).apply {
            background = look.shape(look.soft2, 27)
            gravity = Gravity.CENTER
            textSize = 22f
            inputType = android.text.InputType.TYPE_CLASS_TEXT or android.text.InputType.TYPE_TEXT_FLAG_CAP_CHARACTERS or android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        }
        return middle(centered(getString(R.string.write), 30, look.text, 700), f, look.key(R.string.connect, R.drawable.ic_check) { if (f.text.isNotBlank()) { join(f.text.toString()); draw() } }, look.quiet(R.string.cancel) { back() })
    }

    private fun scanner(): View = look.column(12).apply {
        setBackgroundColor(Color.BLACK)
        addView(Scanner(this@Main) { code ->
            page = Page.HOME
            if (code != null) join(code) else said = getString(R.string.nocamera)
            draw()
        }, LinearLayout.LayoutParams(-1, 0, 1f))
        addView(look.quiet(R.string.cancel) { back() }.apply { setTextColor(Color.WHITE) })
    }

    private fun number(q: JSONObject): View {
        val square = { icon: Int -> FrameLayout(this).apply { background = look.shape(look.soft2, 24); addView(look.icon(icon, 30, look.accent), FrameLayout.LayoutParams(look.dp(30), look.dp(30), Gravity.CENTER)); layoutParams = LinearLayout.LayoutParams(look.dp(70), look.dp(70)) } }
        val wire = View(this).apply { setBackgroundColor(look.accent); alpha = .7f; layoutParams = LinearLayout.LayoutParams(look.dp(40), look.dp(2)) }
        val two = look.row(0, square(R.drawable.ic_phone), wire, square(R.drawable.ic_monitor)).apply { gravity = Gravity.CENTER }
        val n = centered(q.getString("number").chunked(3).joinToString(" "), 60, look.text, 300)
        if (q.optBoolean("said")) return middle(two, n, centered(getString(R.string.waiting), 16, look.muted), look.quiet(R.string.cancel) { question = null; link.ask("cancel"); draw() })
        return middle(two, n, centered(getString(R.string.same, q.getString("name")), 16, look.muted),
            look.key(R.string.yes, R.drawable.ic_check) { link.ask("answer", "yes" to true); q.put("said", true); draw() },
            look.quiet(R.string.no) { question = null; link.ask("answer", "yes" to false); draw() })
    }

    private fun home(pc: Link.Computer): View {
        val body = look.column(12).apply { setPadding(look.side(18), look.dp(4), look.side(18), look.dp(24)) }
        body.addView(look.row(10, look.key(R.string.send, R.drawable.ic_send) { pick(FOR_COMPUTER) }.wide(), look.round(R.string.lock, R.drawable.ic_lock) { if (link.here) { link.say("do" to "lock"); say(R.string.locked) } else say(R.string.away) }))
        // The assistant.
        body.addView(look.row(12, look.icon(R.drawable.ic_chat, 22, look.accent), look.words(getString(R.string.ask, link.chat.name), 16, look.muted, 500, 1).wide()).apply {
            background = look.shape(look.soft2, 27)
            minimumHeight = look.dp(54)
            setPadding(look.dp(18), 0, look.dp(18), 0)
            setOnClickListener { if (link.chat.view == null) link.chat.open(""); page = Page.CHAT; draw() }
        })
        body.addView(note())
        progress?.let { p ->
            val size = p.getLong("size")
            val bar = ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal).apply {
                max = 1000
                progress = (p.getLong("done") * 1000 / maxOf(1, size)).toInt()
                progressTintList = android.content.res.ColorStateList.valueOf(look.accent)
            }
            val how = getString(if (p.getBoolean("out")) R.string.sendingNow else R.string.gettingNow, Formatter.formatShortFileSize(this, p.getLong("done")), Formatter.formatShortFileSize(this, size))
            body.addView(look.card(look.words(p.getString("name"), 16, look.text, 600, 1), look.words(how, 13, look.muted), bar, gap = 4))
        }
        link.state?.optJSONObject("media")?.takeIf { link.here }?.let { m ->
            val play = m.optBoolean("playing")
            body.addView(look.card(look.row(10, look.picture(link.cover, 48, 12), look.column(0, look.words(m.s("title"), 16, look.text, 600, 1), look.words(m.s("artist"), 13, look.muted, 400, 1)).wide(),
                look.round(R.string.previous, R.drawable.ic_previous, 0, size = 40) { media("previous") },
                look.round(if (play) R.string.pause else R.string.play, if (play) R.drawable.ic_pause else R.drawable.ic_play, Color.WHITE, 0xFF16181F.toInt()) { media("toggle") },
                look.round(R.string.next, R.drawable.ic_next, 0, size = 40) { media("next") })))
        }
        if (link.moved.isNotEmpty()) {
            body.addView(look.words(getString(R.string.files), 19, look.text, 700).apply { setPadding(look.dp(4), look.dp(8), 0, 0) })
            body.addView(look.card(*link.moved.map { f ->
                look.row(12, look.icon(if (f.out) R.drawable.ic_upload else R.drawable.ic_download, 22, look.accent), look.column(0, look.words(f.name, 16, look.text, 600, 1),
                    look.words("${getString(if (f.out) R.string.fromPhone else R.string.fromPc)}, ${DateUtils.formatDateTime(this, f.at, DateUtils.FORMAT_SHOW_TIME)}", 13, look.muted)).wide())
            }.toTypedArray()))
        }
        body.addView(look.quiet(R.string.forget) { sure(R.string.forgetSure, R.string.forgetYes) { said = ""; link.ask("forget", "id" to pc.id) } })
        return ScrollView(this).apply {
            tag = "home"
            isVerticalScrollBarEnabled = false // It would flash each time the page is made again.
            addView(look.column(0, hero(pc), body))
        }
    }

    // ---------- Lite's apps ----------

    /** The widget of Notes: the last note, and the app when it is tapped. */
    private fun note(): View {
        val n = Notes.last(this)
        return look.column(4, look.words(n?.first ?: getString(R.string.notes), 17, Color.WHITE, 700, 1), look.words(n?.second ?: getString(R.string.noNotes), 14, 0xCCFFFFFF.toInt(), 400, 4)).apply {
            background = look.shape(NOTE, 22)
            minimumHeight = look.dp(120)
            setPadding(look.dp(16), look.dp(14), look.dp(16), look.dp(14))
            contentDescription = getString(R.string.notes)
            setOnClickListener { open("lite-notes", it, NOTE) }
            tile = this
        }
    }

    /** The widget on the page now. */
    private var tile: View? = null

    private fun place(widget: View): android.graphics.Rect {
        val r = android.graphics.Rect(0, 0, widget.width, widget.height)
        root.offsetDescendantRectToMyCoords(widget, r)
        return r
    }

    private fun open(name: String, widget: View, color: Int) {
        if (app != null) return
        val r = place(widget)
        val v = AppView(this, name, color, { dark ->
            if (Build.VERSION.SDK_INT >= 30) (WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS).let { window.insetsController?.setSystemBarsAppearance(if (dark) 0 else it, it) }
        }, { back ->
            lay()
            val now = root.getChildAt(0)
            now.alpha = 0f
            now.viewTreeObserver.addOnPreDrawListener(object : android.view.ViewTreeObserver.OnPreDrawListener {
                override fun onPreDraw(): Boolean {
                    now.viewTreeObserver.removeOnPreDrawListener(this)
                    // (After the one that scrolls it back.)
                    root.post { back(tile?.takeIf { it.isAttachedToWindow }?.let(::place) ?: r) }
                    return true
                }
            })
        }) {
            app?.let(root::removeView)
            app = null
            root.getChildAt(0)?.apply { alpha = 1f; scaleX = 1f; scaleY = 1f; bars(tag == "home") }
            pad()
        }
        app = v
        root.addView(v, FrameLayout.LayoutParams(-1, -1))
        pad()
        v.open(r)
    }

    private fun media(what: String) = link.say("do" to "media", "what" to what)

    /** The computer: its wallpaper, going into the page, and how it is. */
    private fun hero(pc: Link.Computer) = FrameLayout(this).apply {
        val w = link.wallpaper
        if (w != null) addView(ImageView(context).apply { scaleType = ImageView.ScaleType.CENTER_CROP; setImageBitmap(w) }, FrameLayout.LayoutParams(-1, -1))
        else background = GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM, intArrayOf(look.tone, look.page))
        addView(View(context).apply { background = GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM, intArrayOf(look.page and 0xFFFFFF, look.page and 0xFFFFFF or (0x60 shl 24), look.page)) }, FrameLayout.LayoutParams(-1, -1))
        val b = link.state?.optJSONObject("battery")?.takeIf { link.here }
        val how = when {
            !link.here -> said.ifEmpty { getString(R.string.away) }
            b == null -> ""
            else -> getString(if (b.optBoolean("charging")) R.string.charging else R.string.battery, b.getInt("percent"))
        }
        val who = look.column(2, look.words(getString(if (link.here) R.string.here else R.string.absent), 14, if (link.here) look.accent else look.muted, 700), look.words(pc.name, 30, look.text, 700, 1))
        if (how.isNotEmpty()) who.addView(look.words(how, 15, look.muted))
        addView(who.apply { setPadding(look.side(22), 0, look.side(22), look.dp(12)) }, FrameLayout.LayoutParams(-1, WRAP_CONTENT, Gravity.BOTTOM))
        layoutParams = LinearLayout.LayoutParams(-1, look.dp(300))
    }

    // ---------- files, camera ----------

    fun pick(what: Int) = startActivityForResult(Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*").putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true), what)

    private fun may(what: Int): Boolean = (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED).also { if (!it) requestPermissions(arrayOf(Manifest.permission.CAMERA), what) }

    private fun scan() { if (may(SCAN)) { page = Page.SCAN; said = ""; draw() } }

    fun photo() {
        if (!may(PHOTO)) return
        photo = ChatPage.place(this)
        val to = photo ?: return say(R.string.oldPhone)
        runCatching { startActivityForResult(ChatPage.camera(to), PHOTO) }.onFailure { contentResolver.delete(to, null, null) }
    }

    override fun onRequestPermissionsResult(code: Int, what: Array<String>, got: IntArray) {
        val yes = got.firstOrNull() == PackageManager.PERMISSION_GRANTED
        when {
            yes && code == PHOTO -> photo()
            yes -> scan()
            code == SCAN -> { said = getString(R.string.nocamera); draw() }
        }
    }

    override fun onActivityResult(code: Int, result: Int, data: Intent?) {
        if (code == PHOTO) {
            val p = photo ?: return
            photo = null
            if (result == RESULT_OK) { link.chat.attach(p); chat?.files() } else contentResolver.delete(p, null, null)
            return
        }
        if (result != RESULT_OK || data == null) return
        val many = data.clipData
        val all = if (many != null) (0 until many.itemCount).map { many.getItemAt(it).uri } else listOfNotNull(data.data)
        if (code == FOR_CHAT) { all.forEach(link.chat::attach); chat?.files() } else link.computers.firstOrNull()?.let { pc -> all.forEach { link.send(pc, it) } }
    }

    companion object {
        const val NOTE = 0xFF3B2F08.toInt()
        const val FOR_COMPUTER = 1
        const val SCAN = 2
        const val FOR_CHAT = 3
        const val PHOTO = 4
    }
}
