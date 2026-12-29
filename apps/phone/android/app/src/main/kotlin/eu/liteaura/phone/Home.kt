package eu.liteaura.phone

import android.text.format.DateUtils
import android.text.format.Formatter
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.concurrent.Executors

/**
 * What the home shows of this phone and its computer. The home is Lite's own `lite-thread`,
 * the program that is the home of a computer too (its `src/phone.rs`): it is told in JSON.
 */
class Home(private val main: Main) {
    private val link get() = main.link
    private var told = ""
    private var cover: Pair<android.graphics.Bitmap, String>? = null
    private val work = Executors.newSingleThreadExecutor()

    private fun s(id: Int, vararg a: Any) = main.getString(id, *a)
    private fun named(vararg all: Pair<String, Int>) = JSONArray(all.map { JSONObject().put("id", it.first).put("name", s(it.second)) })

    /** Tells what changed; `all`: the program just started and knows nothing. */
    fun tell(said: String, progress: JSONObject?, all: Boolean = false) {
        val now = JSONObject().put("computer", computer(said, progress)).put("music", music()).put("moved", moved()).put("wide", main.wide)
            .put("apps", named("lite-notes" to R.string.notes, "lite-tasks" to R.string.tasks, "lite-calendar" to R.string.calendar, "lite-contacts" to R.string.contacts, "chat" to R.string.chat, "settings" to R.string.settings)).toString()
        if (now == told && !all) return
        told = now
        say("phone $now")
    }

    fun say(message: String) = say(main, "lite-thread", message)

    private fun computer(said: String, progress: JSONObject?): JSONObject {
        val pc = link.computers.firstOrNull()
        if (pc == null) {
            val waits = said == s(R.string.looking)
            return JSONObject().put("name", s(R.string.start)).put("how", said.ifEmpty { s(R.string.startHow) })
                .put("actions", if (waits) named("cancel" to R.string.cancel) else named("scan" to R.string.scan, "write" to R.string.write))
        }
        val b = link.state?.optJSONObject("battery")?.takeIf { link.here }
        val how = progress?.let { p ->
            s(if (p.getBoolean("out")) R.string.sendingNow else R.string.gettingNow, Formatter.formatShortFileSize(main, p.getLong("done")), Formatter.formatShortFileSize(main, p.getLong("size")))
        } ?: listOfNotNull(said.ifEmpty { s(if (link.here) R.string.here else R.string.absent) },
            b?.let { s(if (it.optBoolean("charging")) R.string.charging else R.string.battery, it.getInt("percent")) }).joinToString(" \u00B7 ")
        return JSONObject().put("name", pc.name).put("how", how).put("actions", named("chat" to R.string.chat, "send" to R.string.send, "settings" to R.string.settings))
    }

    private fun music(): JSONObject? {
        val m = link.state?.optJSONObject("media")?.takeIf { link.here && link.wishes.music } ?: return null
        val play = m.optBoolean("playing")
        return JSONObject().put("title", m.s("title")).put("artist", m.s("artist")).put("playing", play).put("cover", picture())
            .put("actions", named("previous" to R.string.previous, "toggle" to if (play) R.string.pause else R.string.play, "next" to R.string.next))
    }

    /** The file of the cover: another one for each, so that it is seen that it changed. */
    private fun picture(): String {
        val b = link.cover ?: return ""
        cover?.takeIf { it.first === b }?.let { return it.second }
        val f = File(main.cacheDir, "cover-${System.currentTimeMillis()}.jpg")
        cover?.let { File(it.second).delete() } ?: main.cacheDir.listFiles { _, n -> n.startsWith("cover-") }?.forEach(File::delete)
        f.outputStream().use { b.compress(android.graphics.Bitmap.CompressFormat.JPEG, 90, it) }
        cover = b to f.path
        return f.path
    }

    private fun moved(): JSONArray {
        val files = link.moved.map { JSONObject().put("app", "files").put("name", it.name).put("how", s(if (it.out) R.string.fromPhone else R.string.fromPc)).put("at", it.at / 1000).put("uri", it.uri) }
        val chats = link.chat.list.filter { it.optLong("at") > 0 }.map { JSONObject().put("app", "chat").put("name", it.s("title")).put("how", it.s("small")).put("at", it.getLong("at")).put("uri", "chat:" + it.getString("id")) }
        val far = link.things.values.map { JSONObject().put("app", it.s("app")).put("name", it.s("name")).put("how", it.s("place")).put("place", it.s("place")).put("at", it.getLong("at")).put("uri", "pc:" + it.getString("id")).put("picture", it.s("picture")) }
        return JSONArray(files + chats + far)
    }

    fun stop() = work.shutdown()

    companion object {
        /** A message to a program of Lite that runs on this phone. False: it does not run. */
        fun say(at: android.content.Context, app: String, message: String) = Native.bus(at.filesDir.path, app, message)
    }
}
