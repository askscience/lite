package eu.liteaura.phone

import android.app.Application
import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.provider.Settings
import android.webkit.MimeTypeMap
import org.json.JSONObject
import java.io.File
import java.util.concurrent.Executors

/** The Rust side: native/src/lib.rs. */
object Native {
    init { System.loadLibrary("litephone") }

    fun interface Listener { fun news(json: String) }

    @JvmStatic external fun start(context: Context, file: String, inbox: String, name: String, listener: Listener)
    @JvmStatic external fun ask(json: String)
    @JvmStatic external fun scan(light: ByteArray, w: Int, h: Int, stride: Int): String?
}

class App : Application() {
    lateinit var link: Link
    override fun onCreate() {
        super.onCreate()
        link = Link(this)
    }
}

/** The link to the computers, one for the whole app. What it hears arrives on the main thread. */
class Link(private val app: Application) {
    class Computer(val id: String, val name: String)

    var computers = listOf<Computer>()
        private set
    var hear: ((JSONObject) -> Unit)? = null

    private val main = Handler(Looper.getMainLooper())
    private val files = Executors.newSingleThreadExecutor()
    private val lock = app.getSystemService(WifiManager::class.java).createMulticastLock("lite-phone").apply { setReferenceCounted(false) }

    init {
        val name = Settings.Global.getString(app.contentResolver, Settings.Global.DEVICE_NAME) ?: Build.MODEL
        val inbox = File(app.filesDir, "in")
        Native.start(app, File(app.filesDir, "phone.json").path, inbox.path, name) { json ->
            val n = JSONObject(json)
            if (n.getString("is") == "got") files.execute { keep(n); tell(n) } else tell(n)
        }
    }

    private fun tell(n: JSONObject) {
        main.post {
            if (n.getString("is") == "devices") {
                val d = n.getJSONArray("devices")
                computers = (0 until d.length()).map { d.getJSONObject(it) }.map { Computer(it.getString("id"), it.getString("name")) }
            }
            hear?.invoke(n)
        }
    }

    /** Hears calls on the Wi-Fi only while the app is seen: it costs battery. */
    fun seen(yes: Boolean) = if (yes) lock.acquire() else lock.release()

    fun ask(what: String, vararg with: Pair<String, Any>) =
        Native.ask(JSONObject().put("do", what).apply { with.forEach { put(it.first, it.second) } }.toString())

    fun send(to: Computer, uri: Uri) = files.execute {
        val name = nameOf(uri)
        val fd = runCatching { app.contentResolver.openFileDescriptor(uri, "r") }.getOrNull()?.detachFd() ?: -1
        ask("send", "to" to to.id, "name" to name, "source" to JSONObject().put("fd", fd))
    }

    private fun nameOf(uri: Uri): String =
        runCatching {
            app.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null }
        }.getOrNull() ?: uri.lastPathSegment ?: "file"

    /** Moves what arrived from the app's own files to Downloads. */
    private fun keep(n: JSONObject) {
        val from = File(n.getString("path"))
        val name = n.getString("name")
        runCatching {
            if (Build.VERSION.SDK_INT >= 29) {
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
            } else {
                from.copyTo(File(app.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS), name), overwrite = true)
            }
            from.delete()
        }
    }
}
