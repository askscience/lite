package eu.liteaura.phone

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.WindowInsets
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import org.json.JSONObject

/** The first trial: connect to a computer, send it a file, take the ones it sends. */
class Main : Activity() {
    private val link get() = (application as App).link
    private lateinit var page: LinearLayout
    private var scanning = false
    private var question: JSONObject? = null
    private var said = ""
    private var progress = -1
    /** Shared with this app, to send as soon as there is a computer. */
    private var shared = listOf<Uri>()

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        page = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            setOnApplyWindowInsetsListener { v, i ->
                val pad = dp(24)
                if (Build.VERSION.SDK_INT >= 30) {
                    val b = i.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
                    v.setPadding(b.left + pad, b.top + pad, b.right + pad, b.bottom + pad)
                } else v.setPadding(pad, pad, pad, pad)
                i
            }
        }
        setContentView(page)
        if (state == null) take(intent)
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
        link.seen(true)
        draw()
    }

    override fun onStop() {
        super.onStop()
        link.hear = null
        link.seen(false)
        scanning = false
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
        said = getString(R.string.looking)
        link.ask("join", "link" to text)
    }

    private fun hear(n: JSONObject) {
        val name = n.optString("name")
        when (n.getString("is")) {
            "devices" -> sendShared()
            "question" -> { question = n; said = "" }
            "paired" -> { question = null; said = "" }
            "unpaired" -> { question = null; said = getString(R.string.unpaired) }
            "progress" -> {
                progress = (n.getLong("done") * 1000 / maxOf(1, n.getLong("size"))).toInt()
                said = getString(if (n.getBoolean("out")) R.string.sending else R.string.getting, name)
            }
            "sent" -> { progress = -1; said = getString(R.string.sent, name) }
            "got" -> { progress = -1; said = getString(R.string.got, name) }
            "unsent" -> {
                progress = -1
                said = getString(when (n.getString("why")) {
                    "away" -> R.string.away
                    "forgotten" -> R.string.forgotten
                    "unkept" -> R.string.unkept
                    "unread" -> R.string.unread
                    else -> R.string.lost
                }, name)
            }
            "down" -> said = n.getString("why")
        }
        draw()
    }

    private fun draw() {
        page.removeAllViews()
        val q = question
        val pc = link.computers.firstOrNull()
        when {
            scanning -> {
                page.addView(Scanner(this) { code ->
                    scanning = false
                    if (code != null) join(code) else said = getString(R.string.nocamera)
                    draw()
                }, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
                button(R.string.cancel) { scanning = false; draw() }
            }
            q != null -> {
                text(getString(R.string.same, q.getString("name")), 18f)
                text(q.getString("number").chunked(3).joinToString(" "), 44f)
                button(R.string.yes) { answer(true) }
                button(R.string.no) { answer(false) }
            }
            pc != null -> {
                text(getString(R.string.paired, pc.name), 22f)
                status()
                button(R.string.send) {
                    startActivityForResult(Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*").putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true), PICK)
                }
                button(R.string.forget) { said = ""; link.ask("forget", "id" to pc.id) }
            }
            else -> {
                text(getString(R.string.none), 18f)
                status()
                button(R.string.scan) { scan() }
            }
        }
    }

    private fun answer(yes: Boolean) {
        question = null
        said = if (yes) getString(R.string.waiting) else ""
        link.ask("answer", "yes" to yes)
        draw()
    }

    private fun scan() {
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            scanning = true
            draw()
        } else requestPermissions(arrayOf(Manifest.permission.CAMERA), CAMERA)
    }

    override fun onRequestPermissionsResult(code: Int, what: Array<String>, got: IntArray) {
        if (got.firstOrNull() == PackageManager.PERMISSION_GRANTED) scan() else { said = getString(R.string.nocamera); draw() }
    }

    override fun onActivityResult(code: Int, result: Int, data: Intent?) {
        val pc = link.computers.firstOrNull()
        if (code != PICK || result != RESULT_OK || data == null || pc == null) return
        val many = data.clipData
        val all = if (many != null) (0 until many.itemCount).map { many.getItemAt(it).uri } else listOfNotNull(data.data)
        all.forEach { link.send(pc, it) }
    }

    private fun status() {
        if (said.isNotEmpty()) text(said, 16f)
        if (progress >= 0) page.addView(ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal).apply { max = 1000; progress = this@Main.progress }, LinearLayout.LayoutParams(dp(280), dp(24)))
    }

    private fun text(s: String, size: Float) = page.addView(TextView(this).apply {
        text = s
        textSize = size
        gravity = Gravity.CENTER
        setPadding(0, dp(8), 0, dp(16))
    })

    private fun button(s: Int, run: (View) -> Unit) = page.addView(Button(this).apply {
        setText(s)
        setOnClickListener(run)
    }, LinearLayout.LayoutParams(dp(280), LinearLayout.LayoutParams.WRAP_CONTENT))

    private fun dp(n: Int) = (n * resources.displayMetrics.density).toInt()

    private companion object {
        const val PICK = 1
        const val CAMERA = 2
    }
}
