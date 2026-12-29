package eu.liteaura.phone

import android.app.Application
import android.content.ContentValues
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.net.ConnectivityManager
import android.net.Network
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.util.Base64
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.provider.Settings
import android.webkit.MimeTypeMap
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.concurrent.Executors

/** The Rust side: native/src/lib.rs. */
object Native {
    init { System.loadLibrary("litephone") }

    fun interface Listener { fun news(json: String) }

    @JvmStatic external fun start(context: Context, file: String, inbox: String, name: String, listener: Listener)
    @JvmStatic external fun ask(json: String)
    /** The apps whose rows are made one with the computer's, with a space between them. */
    @JvmStatic external fun apps(): String
    /** The answer to the computer about the rows of an app of `files`, or null. */
    @JvmStatic external fun same(files: String, app: String, json: String): String?
    /** Says `message` to the program `app` of Lite, which runs in `files`. */
    @JvmStatic external fun bus(files: String, app: String, message: String): Boolean
    /** The apps that wrote something since the last look. */
    @JvmStatic external fun written(files: String): String
    @JvmStatic external fun scan(light: ByteArray, w: Int, h: Int, stride: Int): String?
}

class App : Application() {
    lateinit var link: Link
    override fun onCreate() {
        super.onCreate()
        link = Link(this)
        // Before a widget is tapped: the first time takes a second.
        kotlin.concurrent.thread(name = "assets") { Assets.ready(this) }
    }
}

/** The link to the computers, one for the whole app. What it hears arrives on the main thread. */
class Link(private val app: Application) {
    private companion object { const val LOOK = 1500L }

    class Computer(val id: String, val name: String)

    /** A file on its way or arrived, for the list of the last ones. */
    class Moved(val name: String, val out: Boolean, val at: Long, val uri: String)

    /** The computer's files and photos it told of, by id; and those that were asked for, to open. */
    val things = LinkedHashMap<String, JSONObject>()
    val wanted = HashSet<String>()
    private val small = File(app.cacheDir, "things").apply { mkdirs() }

    var computers = listOf<Computer>()
        private set
    /** Heard after what is kept here is up to date. */
    var hear: ((JSONObject) -> Unit)? = null
    /** The talk with the computer is open. */
    var here = false
        private set
    /** Its battery and what plays. */
    var state: JSONObject? = null
        private set
    var cover: Bitmap? = null
        private set
    var wallpaper: Bitmap? = null
        private set
    val moved = ArrayDeque<Moved>()
    val chat = Chat(this)
    private val kept = app.getSharedPreferences("computer", Context.MODE_PRIVATE)
    val wishes = Wishes(app)
    private val ringing = Ringing(app)
    val clip = Clip(app, this)
    private val wallpaperFile = File(app.filesDir, "wallpaper.jpg")

    private val main = Handler(Looper.getMainLooper())
    private val files = Executors.newSingleThreadExecutor()
    private val lock = app.getSystemService(WifiManager::class.java).createMulticastLock("lite-phone").apply { setReferenceCounted(false) }

    init {
        wallpaper = BitmapFactory.decodeFile(wallpaperFile.path)
        runCatching { JSONArray(kept.getString("moved", "[]")) }.getOrNull().all().forEach { moved.addLast(Moved(it.s("name"), it.optBoolean("out"), it.optLong("at"), it.s("uri"))) }
        app.getSystemService(ConnectivityManager::class.java).registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) = ask("moved")
        })
        val name = Settings.Global.getString(app.contentResolver, Settings.Global.DEVICE_NAME) ?: Build.MODEL
        val inbox = File(app.filesDir, "in")
        // A trial build comes paired with its test computer (build.sh, PHONE_TRIAL).
        val pairs = File(app.filesDir, "phone.json")
        if (!pairs.exists()) runCatching { app.assets.open("trial.json").use { i -> pairs.outputStream().use(i::copyTo) } }
        Native.start(app, pairs.path, inbox.path, name) { json ->
            val n = JSONObject(json)
            if (n.getString("is") == "got") files.execute { n.put("uri", keep(n)); tell(n) } else tell(n)
        }
    }

    private fun tell(n: JSONObject) {
        main.post {
            take(n)
            hear?.invoke(n)
        }
    }

    private fun take(n: JSONObject) {
        when (n.getString("is")) {
            "devices" -> {
                val d = n.getJSONArray("devices")
                val before = computers.firstOrNull()?.id
                computers = (0 until d.length()).map { d.getJSONObject(it) }.map { Computer(it.getString("id"), it.getString("name")) }
                val now = computers.firstOrNull()?.id
                if (now != before) {
                    if (before != null) leave()
                    if (seen) talk()
                }
            }
            "talking" -> {
                here = true
                say("do" to "hello", "same" to org.json.JSONArray(apps), "wallpaper" to (if (wallpaper != null) kept.getString("mark", null) ?: "" else ""))
                if (wishes.clip) { say("do" to "clip", "on" to true); clip.offer() }
                Allow.key()?.let { say("do" to "key", "key" to it) }
                chat.opened()
                (System.currentTimeMillis() / 1000).let { between(it - 4 * 86_400, it + 3600) }
                notices.forEach { say(*it) }
                notices.clear()
                // (The computer may open the talk too, to let the phone ring.)
                if (!seen) { main.removeCallbacks(hush); main.postDelayed(hush, 20_000) }
                main.removeCallbacks(look)
                main.postDelayed(look, LOOK)
                flush()
            }
            "silent" -> { here = false; chat.closed() }
            "said" -> n.getJSONObject("what").let { val to = it.optString("for"); if (to == "chat") chat.take(it) else if (to in apps) same(to, it) else pc(it) }
            "sent", "got" -> if (!chat.sent(n.getString("name"), true)) {
                moved.addFirst(Moved(n.getString("name"), n.getString("is") == "sent", System.currentTimeMillis(), n.optString("uri")))
                while (moved.size > 200) moved.removeLast()
                val all = JSONArray(moved.map { JSONObject().put("name", it.name).put("out", it.out).put("at", it.at).put("uri", it.uri) })
                kept.edit().putString("moved", all.toString()).apply()
                if (n.getString("is") == "sent") landed(n.getString("name"), true)
            }
            "unsent" -> if (!chat.sent(n.getString("name"), false)) {
                // Away or broken off, it waits; when the computer came back in the meantime it goes soon.
                val waits = n.getString("why") in listOf("away", "lost")
                landed(n.getString("name"), !waits)
                if (waits && here) main.postDelayed(::flush, 5_000)
            }
        }
    }

    /** What the computer says of itself. */
    private fun pc(v: JSONObject) {
        when (v.optString("is")) {
            "state" -> {
                val m = v.optJSONObject("media")
                if (m?.has("jpeg") == true || m == null) cover = m?.let { picture(it.optString("jpeg")) }
                m?.remove("jpeg")
                state = v
            }
            "clip" -> if (wishes.clip) clip.take(v.getString("text"))
            "things" -> {
                v.optJSONArray("rows").all().forEach { things[it.getString("id")] = it.put("picture", smallOf(it.getString("id")).takeIf(File::exists)?.path ?: "") }
                while (things.size > 2000) things.remove(things.keys.first())
            }
            "thumb" -> smallOf(v.getString("id")).let { f ->
                f.writeBytes(Base64.decode(v.getString("jpeg"), Base64.DEFAULT))
                things[v.getString("id")]?.put("picture", f.path)
            }
            "ring" -> if (wishes.ring) ringing.start()
            "wallpaper" -> {
                val b = Base64.decode(v.getString("jpeg"), Base64.DEFAULT)
                wallpaper = BitmapFactory.decodeByteArray(b, 0, b.size) ?: return
                wallpaperFile.writeBytes(b)
                kept.edit().putString("mark", v.getString("mark")).apply()
            }
        }
    }

    private fun smallOf(id: String) = File(small, java.security.MessageDigest.getInstance("SHA-256").digest(id.toByteArray()).joinToString("") { "%02x".format(it) }.take(32) + ".jpg")

    /** Its files and photos: those that a text finds, or of some days. */
    fun find(text: String) { if (here) say("do" to "things", "text" to text) }
    fun between(from: Long, to: Long) { if (here) say("do" to "things", "from" to from, "to" to to) }

    // ---------- the apps' rows ----------

    private val apps = Native.apps().split(' ')
    private val rows = Executors.newSingleThreadExecutor()
    /** Called when the computer's notes, tasks, events or contacts came into this phone's. */
    var noted: (() -> Unit)? = null

    private fun same(name: String, v: JSONObject) = rows.execute {
        val a = Native.same(app.filesDir.path, name, v.toString())?.let(::JSONObject) ?: return@execute
        val touched = a.remove("touched") == true
        main.post {
            tell(name, a)
            if (touched) noted?.invoke()
        }
    }

    private fun tell(name: String, a: JSONObject) {
        val pc = computers.firstOrNull() ?: return
        ask("say", "to" to pc.id, "what" to a.put("for", name))
    }

    /** Whether an app wrote something, for as long as the two talk. */
    private val look = object : Runnable {
        override fun run() {
            if (!here) return
            rows.execute { for (a in Native.written(app.filesDir.path).split(' ').filter(String::isNotEmpty)) main.post { if (here) tell(a, JSONObject().put("is", "changed")) } }
            main.removeCallbacks(this)
            main.postDelayed(this, LOOK)
        }
    }

    // ---------- files that wait ----------

    /** On their way now, by name: the news only tell the name, so one of a name at a time. */
    private val flying = HashMap<String, File>()
    private val outbox = File(app.filesDir, "out")

    /** A copy, before it goes: what another app gave may be gone when the computer is back. */
    private fun wait(uri: Uri, name: String): Boolean {
        val to = File(outbox, "${System.currentTimeMillis()}/${name.replace('/', '_')}")
        return runCatching {
            to.parentFile?.mkdirs()
            checkNotNull(app.contentResolver.openInputStream(uri)).use { i -> to.outputStream().use(i::copyTo) }
        }.onFailure { to.parentFile?.deleteRecursively() }.isSuccess
    }

    /** Sends what waits. */
    private fun flush() {
        files.execute {
            val all = outbox.listFiles()?.sorted()?.flatMap { it.listFiles().orEmpty().toList() }.orEmpty()
            main.post {
                val pc = computers.firstOrNull() ?: return@post
                for (f in all) if (f.name !in flying && f.exists()) {
                    flying[f.name] = f
                    ask("send", "to" to pc.id, "name" to f.name, "source" to JSONObject().put("path", f.path))
                }
            }
        }
    }

    private fun landed(name: String, done: Boolean) {
        val f = flying.remove(name) ?: return
        if (done) {
            files.execute { f.parentFile?.deleteRecursively() }
            flush()
        }
    }

    private fun leave() {
        here = false
        state = null
        cover = null
        wallpaper = null
        wallpaperFile.delete()
        things.clear()
        wanted.clear()
        small.listFiles()?.forEach(File::delete)
        moved.clear()
        kept.edit().remove("moved").apply()
        chat.clear()
    }

    private var seen = false

    /** While the app is seen it hears calls on the Wi-Fi and talks: both cost battery. */
    fun seen(yes: Boolean) {
        seen = yes
        main.removeCallbacks(hush)
        if (yes) { lock.acquire(); if (!here) talk() } else main.postDelayed(hush, 60_000)
    }

    /** Not at once: the PIN, the camera and the choice of a file cover the app for a moment. */
    private val hush = Runnable { lock.release(); ask("hush"); here = false; notices.clear(); chat.closed() }

    private val notices = ArrayDeque<Array<Pair<String, Any>>>()

    /** A notification of this phone, for the computer: said now, or in a short talk opened for it. */
    fun notice(vararg with: Pair<String, Any>) {
        if (here) return say(*with)
        notices.addLast(arrayOf(*with))
        while (notices.size > 20) notices.removeFirst()
        if (seen) return
        talk()
        main.removeCallbacks(hush)
        main.postDelayed(hush, 20_000)
    }

    fun quiet() = ringing.stop()

    private fun talk() = computers.firstOrNull()?.let { ask("talk", "to" to it.id) }

    /** Says something to the computer; `for` the chat, or for itself. */
    fun say(vararg with: Pair<String, Any>, to: String = "pc") {
        val pc = computers.firstOrNull() ?: return
        ask("say", "to" to pc.id, "what" to JSONObject().put("for", to).apply { with.forEach { put(it.first, it.second) } })
    }

    fun ask(what: String, vararg with: Pair<String, Any>) =
        Native.ask(JSONObject().put("do", what).apply { with.forEach { put(it.first, it.second) } }.toString())

    /** Sends a picture for the chat, no larger than a model looks at, or a file as it is. */
    fun sendTagged(uri: Uri, name: String, tag: Long) = files.execute {
        val to = computers.firstOrNull() ?: return@execute
        val small = if (app.contentResolver.getType(uri)?.startsWith("image/") == true) shrink(uri) else null
        val fd = runCatching { (small ?: app.contentResolver.openFileDescriptor(uri, "r"))?.detachFd() }.getOrNull() ?: -1
        ask("send", "to" to to.id, "name" to name, "source" to JSONObject().put("fd", fd), "tag" to tag)
    }

    private fun shrink(uri: Uri): ParcelFileDescriptor? = runCatching {
        if (Build.VERSION.SDK_INT < 28) return null
        val b = ImageDecoder.decodeBitmap(ImageDecoder.createSource(app.contentResolver, uri)) { d, info, _ ->
            val k = 2048f / maxOf(info.size.width, info.size.height)
            if (k < 1) d.setTargetSize((info.size.width * k).toInt().coerceAtLeast(1), (info.size.height * k).toInt().coerceAtLeast(1))
            d.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
        }
        val f = File.createTempFile("photo", ".jpg", app.cacheDir)
        f.outputStream().use { b.compress(Bitmap.CompressFormat.JPEG, 88, it) }
        // (Open, it can go from the folder.)
        ParcelFileDescriptor.open(f, ParcelFileDescriptor.MODE_READ_ONLY).also { f.delete() }
    }.getOrNull()

    fun send(to: Computer, uri: Uri) = files.execute {
        val name = nameOf(uri)
        if (wait(uri, name)) return@execute flush()
        // No room for a copy: it goes at once or not at all.
        val fd = runCatching { app.contentResolver.openFileDescriptor(uri, "r") }.getOrNull()?.detachFd() ?: -1
        ask("send", "to" to to.id, "name" to name, "source" to JSONObject().put("fd", fd))
    }

    fun nameOf(uri: Uri): String =
        runCatching {
            app.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null }
        }.getOrNull() ?: uri.lastPathSegment ?: "file"

    /** Moves what arrived from the app's own files to Downloads; what opens it there. */
    private fun keep(n: JSONObject): String {
        val from = File(n.getString("path"))
        val name = n.getString("name")
        return runCatching {
            val at = if (Build.VERSION.SDK_INT >= 29) {
                val type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase()) ?: "application/octet-stream"
                val r = app.contentResolver
                val v = ContentValues().apply {
                    put(MediaStore.Downloads.DISPLAY_NAME, name)
                    put(MediaStore.Downloads.MIME_TYPE, type)
                    put(MediaStore.Downloads.IS_PENDING, 1)
                }
                val to = checkNotNull(r.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, v))
                checkNotNull(r.openOutputStream(to)).use { out -> from.inputStream().use { it.copyTo(out) } }
                r.update(to, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null)
                to.toString()
            } else {
                from.copyTo(File(app.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS), name), overwrite = true)
                ""
            }
            from.delete()
            at
        }.getOrDefault("")
    }
}

fun picture(b64: String?): Bitmap? =
    if (b64.isNullOrEmpty() || b64 == "null") null else runCatching { Base64.decode(b64, Base64.DEFAULT).let { BitmapFactory.decodeByteArray(it, 0, it.size) } }.getOrNull()

fun JSONArray?.all(): List<JSONObject> = if (this == null) listOf() else (0 until length()).mapNotNull { optJSONObject(it) }

/** A text, empty also when it is null there. */
fun JSONObject.s(k: String): String = if (isNull(k)) "" else optString(k)
