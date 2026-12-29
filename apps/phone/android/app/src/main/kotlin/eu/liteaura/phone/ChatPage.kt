package eu.liteaura.phone

import android.content.ContentValues
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.EditText
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.PopupMenu
import android.widget.ProgressBar
import android.widget.ScrollView
import org.json.JSONObject

/** The computer's assistant on the phone: one chat, or the list of all. */
class ChatPage(private val main: Main, private val look: Look, private val chat: Chat) {
    private val md = Md(look)
    private val talk = look.column(14).apply { setPadding(look.side(20), look.dp(8), look.side(20), look.dp(16)) }
    private val rows = look.column(14)
    private val live = look.column(10)
    private val scroll = ScrollView(main).apply { isFillViewport = false; addView(talk) }
    private val title = look.words("", 17, look.text, 700, 1)
    private val strip = look.row(8)
    private val field = field(main.getString(R.string.message), true)
    private val action = look.round(R.string.sendIt, R.drawable.ic_send, look.accent, look.on) { act() }
    private val ear = look.round(R.string.speak, R.drawable.ic_mic, 0) { if (main.voice.hearing) main.voice.deaf().also { lively() } else listen() }
    /** Talking: what is answered is said aloud, and then it listens again. */
    private var loud = false
    /** The rows that were there at the question: the answer comes after them. */
    private var before = 0
    private val stops = look.round(R.string.stop, R.drawable.ic_stop, look.accent, look.on) { chat.stop() }
    private var listing = false
    private val list = look.column(4).apply { setPadding(look.side(12), look.dp(8), look.side(12), look.dp(24)) }
    private val lists = ScrollView(main).apply { addView(list) }
    private val composer: View
    val view: LinearLayout

    init {
        scroll.setOnScrollChangeListener { _, _, y, _, old -> if (y < old || atEnd()) stick = atEnd() }
        scroll.addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> if (stick) down() }
        talk.addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> if (stick) down() }
        talk.addView(rows)
        talk.addView(live)
        val head = look.row(2,
            look.round(R.string.back, R.drawable.ic_back, 0) { main.back() }, title.wide().apply { setPadding(look.dp(8), 0, 0, 0) },
            look.round(R.string.chats, R.drawable.ic_history, 0) { list(!listing) },
            look.round(R.string.newChat, R.drawable.ic_plus, 0) { list(false); chat.open(""); all() })
        head.setPadding(look.dp(8), look.dp(6), look.dp(8), look.dp(6))
        val box = look.row(6, look.round(R.string.attach, R.drawable.ic_image, 0) { attach(view) }, field.wide(), ear, action, stops).apply {
            background = look.shape(look.soft2, 26)
            setPadding(look.dp(4), look.dp(4), look.dp(4), look.dp(4))
            gravity = Gravity.BOTTOM
        }
        composer = look.column(8, HorizontalScrollView(main).apply { isHorizontalScrollBarEnabled = false; addView(strip) }, box).apply { setPadding(look.side(14), look.dp(6), look.side(14), look.dp(12)) }
        view = look.column(0, head)
        view.addView(scroll, LinearLayout.LayoutParams(-1, 0, 1f))
        view.addView(lists, LinearLayout.LayoutParams(-1, 0, 1f))
        view.addView(composer)
        all()
    }

    fun field(hint: String, many: Boolean, secret: Boolean = false) = EditText(main).apply {
        this.hint = hint
        textSize = 16f
        setTextColor(look.text)
        setHintTextColor(look.muted)
        background = null
        minHeight = look.dp(46)
        gravity = Gravity.CENTER_VERTICAL
        setPadding(look.dp(8), look.dp(8), look.dp(8), look.dp(8))
        inputType = InputType.TYPE_CLASS_TEXT or when {
            secret -> InputType.TYPE_TEXT_VARIATION_PASSWORD
            many -> InputType.TYPE_TEXT_FLAG_MULTI_LINE or InputType.TYPE_TEXT_FLAG_CAP_SENTENCES
            else -> 0
        }
        if (many) maxLines = 6
    }

    /** False when there is nothing to go back from here. */
    fun back(): Boolean = listing.also { if (it) list(false) }

    private fun list(on: Boolean) { listing = on; all() }

    private fun act() {
        val words = field.text.toString().trim()
        if (words.isEmpty() && chat.files.isEmpty()) return
        field.setText("")
        loud = false
        main.voice.quiet()
        chat.send(words)
        files()
        lively()
        stick = true
        down()
    }

    /** The next answer is said aloud. */
    fun aloud() {
        loud = true
        before = chat.rows.size
    }

    private fun listen() {
        main.voice.hear(object : Voice.Ear {
            override fun level(of1: Float) { ear.alpha = .55f + .45f * of1 }
            override fun partial(words: String) = field.setText(words)
            override fun said(words: String?) {
                ear.alpha = 1f
                field.setText("")
                if (words != null) {
                    aloud()
                    chat.send(words)
                    stick = true
                } else loud = false
                lively()
            }
        })
        lively()
    }

    /** The answer is whole: it is said, without the marks of its form. */
    private fun answered() {
        val r = chat.rows.lastOrNull() ?: return
        if (!loud || chat.busy || chat.rows.size <= before || r.getString("kind") != "assistant" || !chat.whole) return
        before = chat.rows.size
        val words = r.s("text").replace(Regex("```.*?```", RegexOption.DOT_MATCHES_ALL), " ").replace(Regex("\\[([^]]*)]\\([^)]*\\)"), "$1").replace(Regex("[*_`#>|]+"), "")
        main.voice.speak(words) { if (loud && view.isAttachedToWindow) listen() }
    }

    private fun attach(at: View) = PopupMenu(main, at, Gravity.START).apply {
        menu.add(R.string.photo).setOnMenuItemClickListener { main.photo(); true }
        menu.add(R.string.fromPhoneFiles).setOnMenuItemClickListener { main.pick(Main.FOR_CHAT); true }
        show()
    }

    fun files() {
        strip.removeAllViews()
        chat.files.toList().forEach { f ->
            strip.addView(look.row(8, look.icon(R.drawable.ic_file, 18, look.accent), look.words(f.name, 14, look.text, 500, 1).apply { maxWidth = look.dp(160) },
                look.icon(R.drawable.ic_close, 16, look.muted).apply { contentDescription = main.getString(R.string.remove) }).apply {
                background = look.shape(look.soft2, 18)
                setPadding(look.dp(12), look.dp(9), look.dp(12), look.dp(9))
                setOnClickListener { chat.files.remove(f); files() }
            })
        }
        strip.visibility = if (chat.files.isEmpty()) View.GONE else View.VISIBLE
    }

    fun hear(n: JSONObject) {
        when (n.getString("is")) {
            "said" -> {
                val v = n.getJSONObject("what")
                if (v.optString("for") != "chat") return
                when (v.optString("is")) {
                    "rows" -> { rowsFrom(chat.from); lively() }
                    "live", "no" -> lively()
                    else -> { head(); if (listing) listed() }
                }
            }
            "talking", "silent", "sent", "unsent" -> lively()
        }
    }

    /** The page stays at its end while more comes, or the keyboard opens, unless one scrolled up. */
    private var stick = true
    private fun atEnd() = talk.height - scroll.height - scroll.scrollY < look.dp(80)
    private fun down() = scroll.post { if (!atVeryEnd()) scroll.scrollTo(0, talk.height) }
    private fun atVeryEnd() = scroll.scrollY >= talk.height - scroll.height

    fun all() {
        scroll.visibility = if (listing) View.GONE else View.VISIBLE
        composer.visibility = scroll.visibility
        lists.visibility = if (listing) View.VISIBLE else View.GONE
        head()
        files()
        if (listing) listed()
        rowsFrom(0)
        lively()
        down()
    }

    private fun head() { title.text = if (listing) main.getString(R.string.chats) else chat.title.ifEmpty { if (chat.view.isNullOrEmpty()) main.getString(R.string.newChat) else chat.name } }

    private fun listed() {
        list.removeAllViews()
        if (chat.list.isEmpty()) list.addView(look.words(main.getString(R.string.noChats), 16, look.muted).apply { gravity = Gravity.CENTER; setPadding(0, look.dp(60), 0, 0) })
        chat.list.forEach { c ->
            val id = c.getString("id")
            val row = look.column(2, look.words(c.s("title"), 16, look.text, 600, 1), look.words(c.s("small"), 14, look.muted, 400, 1))
            row.background = if (id == chat.view) look.shape(look.soft2, 16) else null
            row.setPadding(look.dp(14), look.dp(11), look.dp(14), look.dp(11))
            row.setOnClickListener { chat.open(id); list(false) }
            row.setOnLongClickListener { main.sure(R.string.deleteSure, R.string.delete) { chat.delete(id) }; true }
            list.addView(row)
        }
    }

    // ---------- rows ----------

    private fun rowsFrom(from: Int) {
        while (rows.childCount > from) rows.removeViewAt(rows.childCount - 1)
        for (i in rows.childCount until chat.rows.size) rows.addView(row(chat.rows[i]))
    }

    private fun row(r: JSONObject): View = when (r.getString("kind")) {
        "user" -> bubble(r.s("text"), r.optJSONArray("files").let { f -> if (f == null) listOf() else (0 until f.length()).map { f.getString(it) } })
        "assistant" -> look.column(10, *md.views(r.s("text")).toTypedArray()).apply { if (r.optBoolean("stopped")) addView(look.words(main.getString(R.string.stopped), 14, look.muted)) }
        "error" -> look.card(look.words(r.s("text"), 15))
        "tool" -> tool(r)
        "ask" -> ask(r)
        else -> View(main)
    }

    private fun bubble(text: String, files: List<String>, faint: Boolean = false) = look.column(6).apply {
        gravity = Gravity.END
        files.forEach { addView(look.row(8, look.icon(R.drawable.ic_file, 18, look.accent), look.words(it, 14, look.text, 500, 1)).apply { background = look.shape(look.soft, 16); setPadding(look.dp(12), look.dp(9), look.dp(12), look.dp(9)) }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT)) }
        if (text.isNotEmpty()) addView(look.words(text, 16).apply {
            background = look.shape(look.tone, 20)
            setPadding(look.dp(16), look.dp(10), look.dp(16), look.dp(10))
            maxWidth = minOf(look.dp(520), (resources.displayMetrics.widthPixels * .8f).toInt())
            setTextIsSelectable(true)
        }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
        if (faint) alpha = .6f
    }

    private fun tool(r: JSONObject): View {
        val bad = r.s("error")
        val line = look.row(10, look.icon(if (bad.isEmpty()) R.drawable.ic_check else R.drawable.ic_close, 16, if (bad.isEmpty()) look.accent else look.muted),
            look.words(listOf(r.s("label"), r.s("title"), bad).filter { it.isNotEmpty() }.distinct().joinToString(", "), 14, look.muted, 500, 2).wide())
        val p = picture(r.s("picture")) ?: return line
        val shown = look.picture(p, 0, 16).apply {
            scaleType = android.widget.ImageView.ScaleType.FIT_CENTER
            adjustViewBounds = true
            layoutParams = LinearLayout.LayoutParams(minOf(look.dp(p.width / 2), resources.displayMetrics.widthPixels - 2 * look.side(20)), WRAP_CONTENT)
        }
        return look.column(8, shown, line)
    }

    /** A card that waits for an answer, or says which one it got. */
    private fun ask(r: JSONObject): View {
        val approval = r.s("what") == "approval"
        val card = look.card(look.row(10, look.icon(if (approval) R.drawable.ic_shield else R.drawable.ic_chat, 20, look.accent), look.words(r.s("title").ifEmpty { chat.name }, 16, look.text, 700).wide()))
        if (r.s("text").isNotEmpty()) card.addView(look.words(r.s("text"), 16))
        if (r.s("code").isNotEmpty()) card.addView(md.code(r.s("code")))
        val steps = r.optJSONArray("steps")
        for (i in 0 until (steps?.length() ?: 0)) card.addView(look.row(8, look.words("${i + 1}.", 15, look.accent, 600), look.words(steps!!.getString(i), 15).wide()))
        r.optJSONObject("outcome")?.let { card.addView(look.words(it.s("label"), 14, if (it.optBoolean("ok")) look.accent else look.muted, 600)) }
        if (!r.optBoolean("waits")) return card
        r.optJSONArray("options").all().forEachIndexed { i, o ->
            val b = look.pill(listOf(o.s("label"), o.s("hint")).filter { it.isNotEmpty() }.joinToString("\n"), false) { chat.answer(r, "option", i) }
            b.isEnabled = o.optBoolean("on", true)
            if (!b.isEnabled) b.alpha = .45f
            card.addView(b)
        }
        val words = field(main.getString(R.string.answerIt), !r.optBoolean("secret"), r.optBoolean("secret")).apply { background = look.shape(look.soft2, 14); setPadding(look.dp(14), look.dp(8), look.dp(14), look.dp(8)) }
        val plan = r.s("what") == "plan"
        if (r.optBoolean("field") && !plan) card.addView(look.column(10, words, look.pill(main.getString(R.string.answer), true) { if (words.text.isNotBlank()) chat.answer(r, "text", text = words.text.toString()) }))
        if (approval || plan) {
            val no = look.pill(main.getString(R.string.deny), false) { chat.answer(r, "no") }
            val yes = look.pill(main.getString(if (approval) R.string.allow else R.string.approve), true) {
                if (approval) Allow.sign(main, r, { chat.answer(r, "yes", sign = it) }, { main.say(it) }) else chat.answer(r, "yes")
            }
            card.addView(look.row(10, no.wide(), yes.wide()))
        }
        if (plan) card.addView(look.row(8, words.wide(), look.pill(main.getString(R.string.change), false) { if (words.text.isNotBlank()) chat.answer(r, "changes", text = words.text.toString()) }))
        return card
    }

    /** What is under the rows: what waits, the answer as it comes, what it does now. */
    private fun lively() {
        live.removeAllViews()
        chat.queued.forEach { live.addView(bubble(it, listOf(), true)) }
        if (chat.on && chat.text.isNotEmpty()) md.views(chat.text.toString()).forEach(live::addView)
        val asks = chat.rows.lastOrNull()?.optBoolean("waits") == true
        if (chat.busy && !asks) live.addView(look.row(10, ProgressBar(main).apply { indeterminateTintList = android.content.res.ColorStateList.valueOf(look.accent); layoutParams = LinearLayout.LayoutParams(look.dp(18), look.dp(18)) }, look.words(chat.step, 14, look.muted, 500, 1)))
        val no = chat.no ?: if (main.link.here) null else R.string.away
        if (no != null) live.addView(look.words(main.getString(no), 15, look.muted).apply { gravity = Gravity.CENTER })
        else if (chat.rows.isEmpty() && !chat.busy) live.addView(look.column(6, look.words(main.getString(R.string.ask, chat.name), 26, look.text, 700).apply { gravity = Gravity.CENTER }, look.words(main.getString(R.string.askHow), 15, look.muted).apply { gravity = Gravity.CENTER }).apply { setPadding(0, look.dp(120), 0, 0) })
        stops.visibility = if (chat.on) View.VISIBLE else View.GONE
        ear.background = look.shape(if (main.voice.hearing) look.accent else 0, 23)
        ear.setColorFilter(if (main.voice.hearing) look.on else look.text)
        answered()
        action.visibility = if (chat.on && field.text.isEmpty()) View.GONE else View.VISIBLE
    }

    companion object {
        /** Where the camera puts its picture. */
        fun place(main: Main): Uri? = if (Build.VERSION.SDK_INT < 29) null else main.contentResolver.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI,
            ContentValues().apply { put(MediaStore.Images.Media.DISPLAY_NAME, "Lite ${System.currentTimeMillis()}.jpg"); put(MediaStore.Images.Media.MIME_TYPE, "image/jpeg") })

        fun camera(to: Uri) = Intent(MediaStore.ACTION_IMAGE_CAPTURE).putExtra(MediaStore.EXTRA_OUTPUT, to)
    }
}
