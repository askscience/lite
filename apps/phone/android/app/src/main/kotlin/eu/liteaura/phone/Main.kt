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

/**
 * The app: the home, which is Lite's own thread and always there underneath; over it the
 * apps it opens, the chat, the settings and what connects to a computer.
 */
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
    /** The home, and what it is told. */
    private var thread: AppView? = null
    private lateinit var home: Home
    lateinit var voice: Voice
        private set
    /** What stands over the home: null when nothing does. */
    private var over: View? = null
    /** Lite's own app that is open, over the home or beside it, and its name. */
    private var app: AppView? = null
    private var appName = ""
    /** Room for an app beside the home. */
    val wide get() = resources.configuration.screenWidthDp >= 840
    /** Over everything until the one who holds the phone is known. */
    private var shade: View? = null
    private var known = false
    /** When it was left, and whether only to choose something for it. */
    private var left = 0L
    private var choosing = false

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        root = FrameLayout(this)
        root.setBackgroundColor(GROUND)
        home = Home(this)
        voice = Voice(this)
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
        chat = null
    }

    /** The clock at the top is dark on what is light. */
    private fun bars() {
        if (Build.VERSION.SDK_INT < 30) return
        val both = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
        window.insetsController?.setSystemBarsAppearance(if (over == null || look.dark) 0 else both, both)
    }

    override fun onConfigurationChanged(c: Configuration) {
        super.onConfigurationChanged(c)
        dress()
        over = null
        place()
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
        link.noted = { home.say("look") }
        link.seen(true)
        link.quiet()
        app?.seen(true)
        thread?.seen(true)
        start()
        draw()
        home.say("look")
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
        thread?.seen(false)
        voice.deaf()
        voice.quiet()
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
        thread?.stop()
        voice.stop()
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
            "sent" -> progress = null
            "got" -> { progress = null; if (link.wanted.remove(n.getString("name")) && n.s("uri").isNotEmpty()) file(n.s("uri")) }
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
        if (page == Page.CHAT && chat?.back() == true) return
        if (page == Page.HOME && question == null) return (app ?: thread)?.back() ?: finish()
        getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(root.windowToken, 0)
        voice.deaf()
        voice.quiet()
        page = Page.HOME
        draw()
    }

    @Deprecated("The new way needs Android 13")
    override fun onBackPressed() = back()

    // ---------- pages ----------

    /** The page over the home, and what the home is told. */
    private fun draw() {
        val pc = link.computers.firstOrNull()
        val v = when {
            question != null -> number(question!!)
            page == Page.SCAN -> scanner()
            page == Page.WRITE -> write()
            pc == null -> null
            page == Page.CHAT -> (chat ?: ChatPage(this, look, link.chat).also { chat = it }).view
            page == Page.SETTINGS -> settings(pc)
            else -> null
        }
        val old = over
        if (v !== old) {
            val keeps = (old as? ScrollView)?.scrollY ?: 0
            old?.let(root::removeView)
            over = v
            if (v != null) {
                v.isClickable = true
                if (page != Page.SCAN) v.background = v.background ?: ground()
                root.addView(v, FrameLayout.LayoutParams(-1, -1))
                if (old == null) { thread?.hush(); app?.hush(); v.alpha = 0f; v.translationY = look.dp(28).toFloat(); v.animate().alpha(1f).translationY(0f).setDuration(200) }
                if (v is ScrollView && keeps > 0) v.viewTreeObserver.addOnPreDrawListener(object : android.view.ViewTreeObserver.OnPreDrawListener {
                    override fun onPreDraw(): Boolean {
                        v.viewTreeObserver.removeOnPreDrawListener(this)
                        v.scrollTo(0, keeps)
                        return true
                    }
                })
            }
            shade?.bringToFront()
        }
        pad()
        root.post(::bars)
        home.tell(said, progress)
    }

    private fun ground() = GradientDrawable().apply { gradientType = GradientDrawable.RADIAL_GRADIENT; colors = intArrayOf(look.tone, look.page); setGradientCenter(.7f, -.05f); gradientRadius = resources.displayMetrics.widthPixels * 1.1f }

    private fun pad() {
        // The keyboard is of what is on top.
        val on = over ?: app ?: thread
        thread?.setPadding(bars[0], bars[1], if (wide) 0 else bars[2], if (on === thread) bars[3] else foot)
        app?.setPadding(if (wide) 0 else bars[0], bars[1], bars[2], if (on === app) bars[3] else foot)
        over?.let { it.setPadding(bars[0], bars[1], bars[2], if (it.tag == "home") foot else bars[3]) }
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

    // ---------- the home and Lite's apps ----------

    /** Starts the home, once; one that ended starts again. */
    private fun start() {
        if (thread != null) return
        val v = AppView(this, "lite-thread", GROUND, {}, ::asked) {
            thread?.let(root::removeView)
            thread = null
            root.postDelayed({ if (!isDestroyed) start() }, 1000)
        }
        thread = v
        root.addView(v, 0, FrameLayout.LayoutParams(-1, -1))
        place()
        pad()
        v.open(null)
    }

    /** Where the home and the app beside it stand. */
    private fun place() {
        val side = look.dp(430)
        thread?.layoutParams = FrameLayout.LayoutParams(if (wide) side else -1, -1)
        app?.layoutParams = FrameLayout.LayoutParams(-1, -1).apply { if (wide) leftMargin = side }
    }

    /** What the home asks for (`say` in lite-thread's phone.rs). */
    private fun asked(q: JSONObject) {
        // One that waited while the phone was locked has no say.
        if (shade != null && q.getString("do") != "shown") return
        when (q.getString("do")) {
            "shown" -> home.tell(said, progress, true)
            "back" -> moveTaskToBack(true)
            "open" -> open(q)
            "file" -> file(q.getString("uri"))
            "find" -> { root.removeCallbacks(find); looks = q.getString("text"); root.postDelayed(find, 250) }
            "things" -> link.between(q.getLong("from"), q.getLong("to"))
            "media" -> media(q.getString("what"))
            "ask" -> { talk(); link.chat.open(""); link.chat.send(q.getString("text")); chat?.all() }
            "listen" -> voice.hear(object : Voice.Ear {
                override fun level(of1: Float) { home.say("voice level $of1") }
                override fun partial(words: String) { home.say("voice partial $words") }
                override fun said(words: String?) {
                    // What goes on to the assistant is answered aloud.
                    if (words != null) chat().aloud()
                    home.say(if (words == null) "voice none" else "voice text $words")
                }
            })
            "deaf" -> voice.deaf()
            "computer" -> when (q.getString("what")) {
                "chat" -> talk()
                "send" -> pick(FOR_COMPUTER)
                "settings" -> { page = Page.SETTINGS; draw() }
                "scan" -> scan()
                "write" -> { page = Page.WRITE; draw() }
                "cancel" -> { said = ""; link.ask("cancel"); draw() }
            }
        }
    }

    /** Asked of the computer once the typing rests. */
    private var looks = ""
    private val find = Runnable { if (looks.length > 1) link.find(looks) }

    private fun chat() = chat ?: ChatPage(this, look, link.chat).also { chat = it }

    private fun talk() {
        if (link.computers.isEmpty()) return say(R.string.startHow)
        if (link.chat.view == null) link.chat.open("")
        page = Page.CHAT
        draw()
    }

    private fun file(uri: String) {
        if (uri.startsWith("chat:")) { link.chat.open(uri.substring(5)); return talk() }
        if (uri.startsWith("pc:")) {
            val it = link.things[uri.substring(3)] ?: return
            if (!link.here) return say(R.string.away)
            link.wanted.add(it.s("name"))
            say(R.string.gets)
            return link.say("do" to "fetch", "id" to uri.substring(3))
        }
        val at = Uri.parse(uri)
        runCatching { startActivity(Intent(Intent.ACTION_VIEW).setDataAndType(at, contentResolver.getType(at)).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)) }.onFailure { say(R.string.unread) }
    }

    private fun open(q: JSONObject) {
        val name = q.getString("app")
        val message = q.optString("message")
        when (name) {
            "chat" -> return talk()
            "settings", "computer" -> { if (link.computers.isEmpty()) return say(R.string.startHow); page = Page.SETTINGS; return draw() }
            !in APPS -> return
        }
        val follows = q.optBoolean("follow")
        if (app != null && appName == name) { if (message.isNotEmpty()) Home.say(this, name, message); return }
        if (app != null && !wide) return
        val k = resources.displayMetrics.density
        val card = q.optJSONArray("at")?.takeIf { !wide }?.let { a -> android.graphics.Rect().apply {
            left = bars[0] + (a.getDouble(0) * k).toInt(); top = bars[1] + (a.getDouble(1) * k).toInt()
            right = left + (a.getDouble(2) * k).toInt(); bottom = top + (a.getDouble(3) * k).toInt()
        } }
        val before = app
        lateinit var v: AppView
        v = AppView(this, name, if (wide) GROUND else dark(Color.parseColor(q.getString("color"))), { dark ->
            if (Build.VERSION.SDK_INT >= 30 && !wide) (WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS).let { window.insetsController?.setSystemBarsAppearance(if (dark) 0 else it, it) }
        }) {
            root.removeView(v)
            if (app !== v) return@AppView
            app = null
            thread?.apply { alpha = 1f; scaleX = 1f; scaleY = 1f }
            home.say("look")
            pad()
            bars()
        }
        app = v
        appName = name
        root.addView(v, 1, FrameLayout.LayoutParams(-1, -1))
        place()
        pad()
        if (!follows) thread?.hush()
        if (message.isEmpty() || message == "show") v.open(card) else v.open(card, message)
        // The one it takes the place of goes when the new one is there.
        before?.let { root.postDelayed({ it.stop(); root.removeView(it) }, 350) }
    }

    /** The ground a card grows on until its app is there. */
    private fun dark(c: Int) = Color.rgb(Color.red(c) / 5, Color.green(c) / 5, Color.blue(c) / 5)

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
            code == HEAR -> voice.allowed(yes)
            code != SCAN -> {}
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
        const val FOR_COMPUTER = 1
        const val SCAN = 2
        const val FOR_CHAT = 3
        const val PHOTO = 4
        const val WHO = 5
        const val LOCK = 6
        const val TELL = 7
        const val HEAR = 8
        /** The home's ground: lite-ui's own. */
        const val GROUND = 0xFF07080C.toInt()
        val APPS = listOf("lite-notes", "lite-tasks", "lite-calendar", "lite-contacts")
    }
}
