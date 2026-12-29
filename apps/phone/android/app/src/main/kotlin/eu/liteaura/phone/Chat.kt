package eu.liteaura.phone

import android.net.Uri
import org.json.JSONArray
import org.json.JSONObject
import kotlin.random.Random

/**
 * The computer's chat as this phone knows it: what the computer tells (lite-chat's
 * far.rs) and what is asked of it. The page (ChatPage.kt) draws it.
 */
class Chat(private val link: Link) {
    class File(val uri: Uri, val name: String, val tag: Long)

    var name = "Lite"; private set
    var list = listOf<JSONObject>(); private set
    /** The chat looked at: empty for a new one, null for none. */
    var view: String? = null; private set
    var title = ""; private set
    val rows = ArrayList<JSONObject>()
    /** The answer being written. */
    var on = false; private set
    var step = ""; private set
    val text = StringBuilder()
    var queued = listOf<String>(); private set
    /** Whether the last answer was heard to its end. */
    var whole = true; private set
    /** Why the last question did nothing. */
    var no: Int? = null
    val files = ArrayList<File>()

    /** A question that waits for its files to arrive. */
    private var waits: Triple<String, MutableSet<String>, List<Long>>? = null

    val busy get() = on || waits != null

    private fun ask(what: String, vararg with: Pair<String, Any>) = link.say("do" to what, *with, to = "chat")

    fun opened() {
        ask("chats")
        view?.let { ask("open", "id" to it) }
    }

    fun closed() {
        on = false
        waits = null
    }

    fun clear() {
        closed()
        list = listOf()
        view = null
        empty()
    }

    private fun empty() {
        rows.clear()
        text.clear()
        title = ""
        on = false
        no = null
        queued = listOf()
    }

    fun open(id: String) {
        if (id != view) empty()
        view = id
        ask("open", "id" to id)
    }

    fun delete(id: String) = ask("delete", "id" to id)
    fun stop() = ask("stop")

    fun attach(uri: Uri) {
        files.add(File(uri, link.nameOf(uri), Random.nextLong(1, 1L shl 52)))
    }

    fun send(words: String) {
        no = null
        val all = files.toList()
        files.clear()
        if (all.isEmpty()) return ask("ask", "text" to words)
        waits = Triple(words, all.map { it.name }.toMutableSet(), all.map { it.tag })
        all.forEach { link.sendTagged(it.uri, it.name, it.tag) }
    }

    /** A file got there, or did not. False when it was not one of the chat's. */
    fun sent(name: String, ok: Boolean): Boolean {
        val w = waits ?: return false
        if (name !in w.second) return false
        if (!ok) { waits = null; no = R.string.lost; return true }
        w.second.remove(name)
        if (w.second.isEmpty()) {
            waits = null
            ask("ask", "text" to w.first, "files" to JSONArray(w.third))
        }
        return true
    }

    fun answer(ask: JSONObject, choice: String, i: Int = -1, text: String = "", sign: String? = null) =
        ask("answer", "ask" to ask.getLong("ask"), "choice" to choice, "i" to i, "text" to text, *(if (sign != null) arrayOf("sign" to sign) else arrayOf()))

    /** The first row the last message changed, for the page. */
    var from = 0; private set

    fun take(v: JSONObject) {
        when (v.optString("is")) {
            "chats" -> { name = v.s("name").ifEmpty { "Lite" }; list = v.optJSONArray("chats").all() }
            "chat" -> {
                if (view != null) view = v.getString("id")
                title = v.s("title")
                if (v.optBoolean("gone")) no = R.string.whyGone
            }
            "rows" -> {
                from = v.getInt("from").coerceAtMost(rows.size)
                while (rows.size > from) rows.removeAt(rows.size - 1)
                rows.addAll(v.optJSONArray("rows").all())
            }
            "live" -> {
                on = v.getBoolean("on")
                whole = !on
                step = v.s("step")
                if (v.getBoolean("reset")) text.clear()
                text.append(v.s("add"))
                queued = v.optJSONArray("queued").let { q -> if (q == null) listOf() else (0 until q.length()).map { q.getString(it) } }
            }
            "no" -> no = when (v.s("why")) {
                "setup" -> R.string.whySetup
                "busy" -> R.string.whyBusy
                "gone" -> R.string.whyGone
                "sign" -> R.string.badSign
                else -> R.string.whyOff
            }
        }
    }
}
