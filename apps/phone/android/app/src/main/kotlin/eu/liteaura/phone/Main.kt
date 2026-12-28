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
import android.os.SystemClock
import android.provider.Settings
import android.text.format.DateUtils
import android.text.format.Formatter
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager.LayoutParams.FLAG_SECURE
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.Toast
import org.json.JSONObject

/** The app: connecting to a computer, the computer's page, its chat. */
class Main : Activity() {
    val link get() = (application as App).link
    private enum class Page { HOME, SCAN, WRITE, CHAT, SETTINGS }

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
    /** Lite's own app that is open, over the page. */
    private var app: AppView? = null
    /** Over everything until the one who holds the phone is known. */
    private var shade: View? = null
    private var known = false
    /** When it was left, and whether only to choose something for it. */
    private var left = 0L
    private var choosing = false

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
        root.background = GradientDrawable().apply { gradientType = GradientDrawable.RADIAL_GRADIENT; colors = intArrayOf(look.tone, look.page); setGradientCenter(.7f, -.05f); gradientRadius = resources.displayMetrics.run { maxOf(widthPixels, heightPixels) } * .6f }
        chat = null
    }

    /** The clock at the top is dark on what is light. */
    private fun bars() {
        if (Build.VERSION.SDK_INT < 30) return
        val both = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
        window.insetsController?.setSystemBarsAppearance(if (look.dark) 0 else both, both)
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
        link.quiet()
        app?.seen(true)
        draw()
        guard()
    }

    override fun onWindowFocusChanged(on: Boolean) {
        super.onWindowFocusChanged(on)
        link.clip.front = on
        if (on) link.clip.offer()
    }

    override fun onStop() {
        super.onStop()
        link.hear = null
        link.noted = null
        link.seen(false)
        app?.seen(false)
        if (page == Page.SCAN) page = Page.HOME
        left = SystemClock.elapsedRealtime()
    }

    // ---------- who holds the phone ----------

    /** Asks for the finger or the PIN, when that was chosen and the app was left for a while. */
    private fun guard() {
        val locked = link.wishes.locked
        window.setFlags(if (locked) FLAG_SECURE else 0, FLAG_SECURE)
        val away = SystemClock.elapsedRealtime() - left
        if (left > 0 && away > if (choosing) 300_000 else 30_000) known = false
        choosing = false
        if (!locked || known || !Allow.secure(this)) { known = true; return unveil() }
        if (shade == null) {
            getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(root.windowToken, 0)
            val open = { Allow.who(this, R.string.openTitle, WHO) { known = true; unveil() } }
            shade = middle(look.icon(R.drawable.logo, 104, look.text), look.key(R.string.open, R.drawable.ic_lock, open)).apply { isClickable = true }.also { root.addView(it, FrameLayout.LayoutParams(-1, -1)) }
            open()
        }
    }

    private fun unveil() {
        shade?.let(root::removeView)
        shade = null
        sendShared()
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
        val to = link.computers.firstOrNull()?.takeIf { known || !link.wishes.locked } ?: return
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
            // Forgotten there: only a new code helps, so to the page that asks for it.
            "silent" -> if (n.getString("why") == "forgotten") {
                link.computers.firstOrNull()?.let { link.ask("forget", "id" to it.id) }
                page = Page.HOME
                say(R.string.forgotten)
            }
            "talking" -> said = ""
            "down" -> said = n.getString("why")
            "said" -> when (n.getJSONObject("what").optString("is")) {
                "wallpaper" -> { dress(); return draw() }
                "ring" -> if (link.wishes.ring) AlertDialog.Builder(this).setMessage(R.string.searched).setPositiveButton(R.string.found, null).setOnDismissListener { link.quiet() }.show()
            }
        }
        if (page == Page.CHAT) chat?.hear(n) else if (n.getString("is") != "said" || n.getJSONObject("what").optString("for") == "pc") draw()
    }

    fun say(what: Int) = Toast.makeText(this, what, Toast.LENGTH_LONG).show()

    fun sure(what: Int, yes: Int, run: () -> Unit) {
        AlertDialog.Builder(this).setMessage(what).setPositiveButton(yes) { _, _ -> run() }.setNegativeButton(R.string.cancel, null).show()
    }

    fun back() {
        if (shade != null) { moveTaskToBack(true); return }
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
            page == Page.SETTINGS -> settings(pc)
            else -> home(pc)
        }
        if (root.getChildAt(0) !== v) {
            root.getChildAt(0)?.takeIf { it !== app }?.let(root::removeView)
            root.addView(v, 0, FrameLayout.LayoutParams(-1, -1))
        }
        pad()
        if (app == null) root.post(::bars)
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
        // (The keyboard is of the app over it, or of nobody there.)
        v.setPadding(bars[0], bars[1], bars[2], if (app != null || v.tag == "home") foot else bars[3])
        shade?.setPadding(bars[0], bars[1], bars[2], foot)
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
        fun go() { if (f.text.isNotBlank()) { join(f.text.toString()); draw() } }
        // Enter of the keyboard is the button.
        f.setSingleLine()
        f.imeOptions = android.view.inputmethod.EditorInfo.IME_ACTION_GO
        f.setOnEditorActionListener { _, _, e -> if (e == null || e.action == android.view.KeyEvent.ACTION_DOWN) go(); true }
        return middle(centered(getString(R.string.write), 30, look.text, 700), f, look.key(R.string.connect, R.drawable.ic_check) { go() }, look.quiet(R.string.cancel) { back() })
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

    /** A widget: how many of the page's columns it takes, and how high it is when the page is narrow. */
    private class Tile(val view: View, val span: Int, val height: Int)

    private fun home(pc: Link.Computer): View {
        val wide = resources.configuration.screenWidthDp >= 600
        val hello = when (java.util.Calendar.getInstance().get(java.util.Calendar.HOUR_OF_DAY)) { in 5..12 -> R.string.morning; in 13..17 -> R.string.afternoon; else -> R.string.evening }
        val b = link.state?.optJSONObject("battery")?.takeIf { link.here }
        val how = listOfNotNull(pc.name, said.ifEmpty { getString(if (link.here) R.string.here else R.string.absent) },
            b?.let { getString(if (it.optBoolean("charging")) R.string.charging else R.string.battery, it.getInt("percent")) }).joinToString(" \u00B7 ")
        val top = look.row(8, look.column(1, look.words(getString(hello), 25, look.text, 700, 1), look.words(how, 14, look.muted, 400, 2)).wide(),
            look.round(R.string.settings, R.drawable.ic_settings) { page = Page.SETTINGS; draw() }).apply { setPadding(look.dp(4), look.dp(8), 0, look.dp(4)) }
        val ask = look.row(12, look.icon(R.drawable.ic_chat, 22, look.accent), look.words(getString(R.string.ask, link.chat.name), 16, look.muted, 500, 1).wide()).apply {
            background = look.shape(look.soft2, 27)
            minimumHeight = look.dp(54)
            setPadding(look.dp(18), 0, look.dp(18), 0)
            setOnClickListener { if (link.chat.view == null) link.chat.open(""); page = Page.CHAT; draw() }
        }
        tiles.clear()
        val (first, others) = notes()
        val (day, tasks, people) = Triple(day(wide), tasks(), people())
        val music = music()
        val all = if (wide) listOfNotNull(first, music, day, others, tasks, people, files()) else listOfNotNull(music, first, tasks, day, others ?: people, people.takeIf { others != null }, files())
        return ScrollView(this).apply {
            tag = "home"
            isVerticalScrollBarEnabled = false // It would flash each time the page is made again.
            addView(look.column(14, top, ask, grid(all, if (wide) 4 else 2)).apply { look.dp(if (wide) 28 else 16).let { setPadding(it, look.dp(4), it, look.dp(20)) } })
        }
    }

    /** The widgets in rows; the last of a row takes what is left. */
    private fun grid(all: List<Tile>, columns: Int): View {
        val rows = ArrayList<ArrayList<Tile>>()
        for (t in all) if (rows.isEmpty() || rows.last().sumOf { it.span } + t.span > columns) rows.add(arrayListOf(t)) else rows.last().add(t)
        return look.column(12, *rows.map { r ->
            // (Alone in its row it is as high as what it shows.)
            val high = if (r.size == 1 && r[0].height == 0) WRAP_CONTENT else look.dp(r.maxOf { it.height }.coerceAtLeast(if (r.size > 1) TILE else 0))
            r.forEachIndexed { i, t -> t.view.layoutParams = LinearLayout.LayoutParams(0, high, (if (i == r.size - 1) columns - r.dropLast(1).sumOf { it.span } else t.span).toFloat()) }
            look.row(12, *r.map { it.view }.toTypedArray())
        }.toTypedArray())
    }

    private fun box(color: Int, vararg all: View) = look.column(5, *all).apply {
        background = look.shape(color, 22)
        setPadding(look.dp(15), look.dp(13), look.dp(15), look.dp(13))
    }

    private fun music(): Tile? {
        val m = link.state?.optJSONObject("media")?.takeIf { link.here && link.wishes.music } ?: return null
        val play = m.optBoolean("playing")
        return Tile(look.row(8, look.picture(link.cover, if (resources.configuration.screenWidthDp >= 600) TILE else 78, 0), look.column(0, look.words(m.s("title"), 16, Color.WHITE, 600, 1), look.words(m.s("artist"), 13, 0xB8FFFFFF.toInt(), 400, 1)).wide(),
            look.round(R.string.previous, R.drawable.ic_previous, 0, Color.WHITE, 40) { media("previous") },
            look.round(if (play) R.string.pause else R.string.play, if (play) R.drawable.ic_pause else R.drawable.ic_play, Color.WHITE, 0xFF16181F.toInt()) { media("toggle") },
            look.round(R.string.next, R.drawable.ic_next, 0, Color.WHITE, 40) { media("next") }).apply {
            background = look.shape(MUSIC, 22)
            look.rounded(this, 22)
            setPadding(0, 0, look.dp(12), 0)
            getChildAt(0).layoutParams.height = -1
        }, 2, 78)
    }

    /** What went from one to the other last, what is on its way, and the button that sends. */
    private fun files(): Tile {
        val v = box(FILES, look.row(8, look.words(getString(R.string.files), 16, Color.WHITE, 700, 1).wide(), look.round(R.string.send, R.drawable.ic_send, Color.WHITE, 0xFF16181F.toInt(), 44) { pick(FOR_COMPUTER) }))
        progress?.let { p ->
            val size = p.getLong("size")
            val how = getString(if (p.getBoolean("out")) R.string.sendingNow else R.string.gettingNow, Formatter.formatShortFileSize(this, p.getLong("done")), Formatter.formatShortFileSize(this, size))
            v.addView(look.words(p.getString("name"), 15, Color.WHITE, 500, 1))
            v.addView(look.words(how, 13, 0xB8FFFFFF.toInt()))
            v.addView(ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal).apply {
                max = 1000
                progress = (p.getLong("done") * 1000 / maxOf(1, size)).toInt()
                progressTintList = android.content.res.ColorStateList.valueOf(Color.WHITE)
            })
        }
        for (f in link.moved.take(if (progress == null) 4 else 2)) v.addView(look.row(12, look.icon(if (f.out) R.drawable.ic_upload else R.drawable.ic_download, 20, 0xB8FFFFFF.toInt()), look.column(0, look.words(f.name, 15, Color.WHITE, 500, 1),
            look.words("${getString(if (f.out) R.string.fromPhone else R.string.fromPc)}, ${DateUtils.formatDateTime(this, f.at, DateUtils.FORMAT_SHOW_TIME)}", 13, 0xB8FFFFFF.toInt(), 400, 1)).wide()).apply { setPadding(0, look.dp(3), 0, look.dp(3)) })
        if (progress == null && link.moved.isEmpty()) v.addView(look.words(getString(R.string.noFiles), 14, 0xB8FFFFFF.toInt(), 400, 3))
        return Tile(v, 2, 0)
    }

    // ---------- settings ----------

    private fun settings(pc: Link.Computer): View {
        val w = link.wishes
        val head = look.row(4, look.round(R.string.back, R.drawable.ic_back, 0) { back() }, look.words(getString(R.string.settings), 22, look.text, 700, 1).wide())
        fun part(name: Int, vararg lines: View) = look.column(8, look.words(getString(name), 15, look.muted, 500).apply { setPadding(look.dp(6), look.dp(10), 0, 0) }, look.card(*lines, gap = 0).apply { setPadding(look.dp(16), look.dp(4), look.dp(12), look.dp(4)) })
        fun line(icon: Int, name: CharSequence, vararg end: View) = look.row(14, look.icon(icon, 22, look.accent), look.words(name, 16, look.text, 500, 2).wide(), *end).apply { minimumHeight = look.dp(56) }
        fun wish(icon: Int, name: Int, on: Boolean, change: (Boolean) -> Unit): View {
            val s = look.switch(name, on) { change(it); draw() }
            return line(icon, getString(name), s).apply { setOnClickListener { s.toggle() } }
        }
        val b = link.state?.optJSONObject("battery")?.takeIf { link.here }
        return ScrollView(this).apply {
            tag = "home"
            isVerticalScrollBarEnabled = false
            addView(look.column(8, head,
                part(R.string.toComputer, wish(R.drawable.ic_bell, R.string.notices, w.notices) { on ->
                    w.notices = on
                    if (on && !w.mayRead) sure(R.string.noticesHow, R.string.proceed) { startActivity(Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS)) }
                }, wish(R.drawable.ic_clipboard, R.string.sharedClip, w.clip) { on ->
                    w.clip = on
                    link.say("do" to "clip", "on" to on)
                    if (on) link.clip.offer()
                }),
                part(R.string.toPhone, wish(R.drawable.ic_volume, R.string.ring, w.ring) { on ->
                    w.ring = on
                    if (on && Build.VERSION.SDK_INT >= 33) requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), TELL)
                }, wish(R.drawable.ic_music, R.string.music, w.music) { w.music = it }),
                part(R.string.safety, wish(R.drawable.ic_shield, R.string.guard, w.locked) { on ->
                    when {
                        !on -> { w.locked = false; guard() }
                        !Allow.secure(this@Main) -> say(R.string.setLock)
                        else -> Allow.who(this@Main, R.string.openTitle, LOCK) { lockIt() }
                    }
                }),
                part(R.string.computer, line(R.drawable.ic_monitor, pc.name + (b?.let { "\n" + getString(if (it.optBoolean("charging")) R.string.charging else R.string.battery, it.getInt("percent")) } ?: ""),
                    look.round(R.string.lock, R.drawable.ic_lock, 0) { if (link.here) { link.say("do" to "lock"); say(R.string.locked) } else say(R.string.away) },
                    look.round(R.string.forget, R.drawable.ic_trash, 0) { sure(R.string.forgetSure, R.string.forgetYes) { said = ""; page = Page.HOME; link.ask("forget", "id" to pc.id) } })),
            ).apply { setPadding(look.side(16), look.dp(4), look.side(16), look.dp(24)) })
        }
    }

    private fun lockIt() {
        link.wishes.locked = true
        known = true
        guard()
        draw()
    }

    // ---------- Lite's apps ----------

    /** The widgets of Notes: the note that comes first, and the ones after it. */
    private fun notes(): Pair<Tile, Tile?> {
        val all = First.notes(this, 6)
        val n = all.firstOrNull()
        val first = tile("lite-notes", "note", R.string.notes, NOTE, look.words(n?.title ?: getString(R.string.notes), 16, Color.WHITE, 700, 2),
            look.words(n?.lines?.joinToString("\n") { it.replace("- [ ]", "\u25CB").replace("- [x]", "\u25CF") } ?: getString(R.string.noNotes), 14, PALE, 400, 5))
        if (all.size < 2) return first to null
        return first to tile("lite-notes", "notes", R.string.moreNotes, NOTES, look.words(getString(R.string.moreNotes), 16, Color.WHITE, 700, 1), *all.drop(1).map { look.words(it.title, 14, PALE, 400, 1) }.toTypedArray())
    }

    /** A widget that grows into a Lite app. */
    private fun tile(app: String, key: String, name: Int, color: Int, vararg v: View) = Tile(box(color, *v).apply {
        minimumHeight = look.dp(TILE)
        contentDescription = getString(name)
        setOnClickListener { open(app, key, color) }
        tiles[key] = this
    }, 1, TILE)

    private fun tasks(): Tile {
        val all = First.list(this, "tasks", 5)
        return tile("lite-tasks", "tasks", R.string.tasks, TASKS, look.words(getString(R.string.tasks), 16, Color.WHITE, 700, 1),
            *all.map { t -> look.words("\u25CB  ${t.getString("title")}", 14, if (t.getBoolean("late")) LATE else PALE, 400, 1) }.toTypedArray(),
            *(if (all.isEmpty()) arrayOf(look.words(getString(R.string.noTasks), 14, PALE, 400, 3)) else arrayOf()))
    }

    /** Today, large, and what comes. */
    private fun day(wide: Boolean): Tile {
        val today = java.time.LocalDate.now()
        val lang = resources.configuration.locales[0]
        val all = First.list(this, "calendar", if (wide) 4 else 3)
        val lines = all.map { e ->
            val on = java.time.LocalDate.parse(e.getString("date"))
            val day = if (on == today) "" else on.format(java.time.format.DateTimeFormatter.ofPattern("EEE d", lang)) + " "
            look.words(listOf(day.trim(), e.getString("time"), e.getString("title")).filter(String::isNotEmpty).joinToString(" "), 14, if (on == today) Color.WHITE else PALE, 400, 1)
        }
        return tile("lite-calendar", "day", R.string.calendar, DAY, look.words(today.dayOfWeek.getDisplayName(java.time.format.TextStyle.FULL, lang).uppercase(lang), 13, 0xFF9DB7FF.toInt(), 700, 1),
            look.words(today.dayOfMonth.toString(), 40, Color.WHITE, 300, 1).apply { includeFontPadding = false },
            *lines.toTypedArray(), *(if (all.none { it.getString("date") == today.toString() } && all.size < 3) arrayOf(look.words(getString(R.string.freeToday), 14, PALE, 400, 1)) else arrayOf()))
    }

    private fun people(): Tile {
        val all = JSONObject(First.of(this, "contacts", 5) ?: """{"names":[]}""")
        val names = all.getJSONArray("names").let { a -> (0 until a.length()).map(a::getString) }
        val name = if (all.optBoolean("favorites")) R.string.favorites else R.string.contacts
        return tile("lite-contacts", "people", name, PEOPLE, look.words(getString(name), 16, Color.WHITE, 700, 1), *names.map { look.words(it, 14, PALE, 400, 1) }.toTypedArray(),
            *(if (names.isEmpty()) arrayOf(look.words(getString(R.string.noContacts), 14, PALE, 400, 3)) else arrayOf()))
    }

    /** Notes alone, before there is a computer. */
    private fun note() = notes().first.view

    /** The widgets on the page now, by name. */
    private val tiles = HashMap<String, View>()

    private fun place(widget: View): android.graphics.Rect {
        val r = android.graphics.Rect(0, 0, widget.width, widget.height)
        root.offsetDescendantRectToMyCoords(widget, r)
        return r
    }

    private fun open(name: String, key: String, color: Int) {
        val widget = tiles[key]
        if (app != null || widget == null) return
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
                    root.post { back(tiles[key]?.takeIf { it.isAttachedToWindow }?.let(::place) ?: r) }
                    return true
                }
            })
        }) {
            app?.let(root::removeView)
            app = null
            root.getChildAt(0)?.apply { alpha = 1f; scaleX = 1f; scaleY = 1f; bars() }
            pad()
        }
        app = v
        root.addView(v, FrameLayout.LayoutParams(-1, -1))
        pad()
        v.open(r)
    }

    private fun media(what: String) = link.say("do" to "media", "what" to what)

    // ---------- files, camera ----------

    fun pick(what: Int) = choose(Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*").putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true), what)

    private fun choose(i: Intent, what: Int) { choosing = true; startActivityForResult(i, what) }

    private fun may(what: Int): Boolean = (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED).also { if (!it) requestPermissions(arrayOf(Manifest.permission.CAMERA), what) }

    private fun scan() { if (may(SCAN)) { page = Page.SCAN; said = ""; draw() } }

    fun photo() {
        if (!may(PHOTO)) return
        photo = ChatPage.place(this)
        val to = photo ?: return say(R.string.oldPhone)
        runCatching { choose(ChatPage.camera(to), PHOTO) }.onFailure { contentResolver.delete(to, null, null) }
    }

    override fun onRequestPermissionsResult(code: Int, what: Array<String>, got: IntArray) {
        val yes = got.firstOrNull() == PackageManager.PERMISSION_GRANTED
        when {
            yes && code == PHOTO -> photo()
            code == TELL -> {}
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
        if (result == RESULT_OK && code == WHO) { known = true; return unveil() }
        if (result == RESULT_OK && code == LOCK) return lockIt()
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
        const val WHO = 5
        const val LOCK = 6
        const val TELL = 7
        const val NOTES = 0xFF26345F.toInt()
        const val TASKS = 0xFF13462F.toInt()
        const val DAY = 0xFF2B3A66.toInt()
        const val PEOPLE = 0xFF5C262B.toInt()
        const val PALE = 0xD0FFFFFF.toInt()
        const val LATE = 0xFFFFB4A9.toInt()
        const val FILES = 0xFF2B2D40.toInt()
        const val MUSIC = 0xFF4A3118.toInt()
        /** The height of a square widget. */
        const val TILE = 158
    }
}
