package eu.liteaura.phone

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioAttributes
import android.media.AudioManager
import android.media.MediaPlayer
import android.media.RingtoneManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification

/** What is chosen in the settings. */
class Wishes(private val at: Context) {
    private val kept = at.getSharedPreferences("wishes", Context.MODE_PRIVATE)
    private fun of(name: String, first: Boolean) = kept.getBoolean(name, first)
    private fun put(name: String, v: Boolean) = kept.edit().putBoolean(name, v).apply()

    /** Android itself decides whether the app may read them. */
    var notices: Boolean
        get() = of("notices", false) && mayRead
        set(v) = put("notices", v)
    var ring: Boolean
        get() = of("ring", true)
        set(v) = put("ring", v)
    var music: Boolean
        get() = of("music", true)
        set(v) = put("music", v)
    /** What is copied on one is on the other too. */
    var clip: Boolean
        get() = of("clip", false)
        set(v) = put("clip", v)
    /** Who holds the phone is asked for before the app opens. */
    var locked: Boolean
        get() = of("locked", false)
        set(v) = put("locked", v)

    val mayRead get() = Settings.Secure.getString(at.contentResolver, "enabled_notification_listeners").orEmpty().split(':').any { ComponentName.unflattenFromString(it)?.packageName == at.packageName }
}

/** The notifications of this phone, for the computer: only while the switch is on. */
class Notices : NotificationListenerService() {
    private val link get() = (application as App).link
    /** The words last sent, by key: many apps post the same again and again. */
    private val said = object : LinkedHashMap<String, String>() {
        override fun removeEldestEntry(e: MutableMap.MutableEntry<String, String>?) = size > 100
    }

    override fun onNotificationPosted(s: StatusBarNotification) {
        val n = s.notification
        if (!link.wishes.notices || s.packageName == packageName || s.isOngoing || n.visibility == Notification.VISIBILITY_SECRET) return
        if (n.flags and (Notification.FLAG_GROUP_SUMMARY or Notification.FLAG_LOCAL_ONLY or Notification.FLAG_FOREGROUND_SERVICE) != 0) return
        if (n.category == Notification.CATEGORY_TRANSPORT || n.category == Notification.CATEGORY_PROGRESS) return
        val title = n.extras.getCharSequence(Notification.EXTRA_TITLE)?.toString().orEmpty()
        val text = (n.extras.getCharSequence(Notification.EXTRA_BIG_TEXT) ?: n.extras.getCharSequence(Notification.EXTRA_TEXT))?.toString().orEmpty()
        if (title.isBlank() && text.isBlank()) return
        if (said.put(s.key, "$title\n$text") == "$title\n$text") return
        val app = runCatching { packageManager.getApplicationLabel(packageManager.getApplicationInfo(s.packageName, 0)).toString() }.getOrDefault(getString(R.string.phone))
        link.notice("do" to "notice", "key" to s.key, "app" to app, "title" to title.take(200), "text" to text.take(600))
    }

    /** Read on the phone, it goes from the computer too; not worth a talk of its own. */
    override fun onNotificationRemoved(s: StatusBarNotification) {
        if (said.remove(s.key) != null && link.wishes.notices && link.here) link.say("do" to "unnotice", "key" to s.key)
    }
}

/** The phone rings aloud, also when it is silent: somebody looks for it from the computer. */
class Ringing(private val at: Context) {
    private var player: MediaPlayer? = null
    private var before = 0
    private val sound = at.getSystemService(AudioManager::class.java)
    private val told = at.getSystemService(NotificationManager::class.java)
    private val main = Handler(Looper.getMainLooper())
    private val end = Runnable { stop() }
    private val found = object : BroadcastReceiver() { override fun onReceive(c: Context, i: Intent) = stop() }

    fun start() {
        if (player != null) return
        val tone = RingtoneManager.getActualDefaultRingtoneUri(at, RingtoneManager.TYPE_RINGTONE) ?: RingtoneManager.getDefaultUri(RingtoneManager.TYPE_ALARM)
        player = runCatching {
            MediaPlayer().apply {
                setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ALARM).setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build())
                setDataSource(at, tone)
                isLooping = true
                prepare()
                start()
            }
        }.getOrNull() ?: return
        before = sound.getStreamVolume(AudioManager.STREAM_ALARM)
        runCatching { sound.setStreamVolume(AudioManager.STREAM_ALARM, sound.getStreamMaxVolume(AudioManager.STREAM_ALARM), 0) }
        main.postDelayed(end, 30_000)
        told.createNotificationChannel(NotificationChannel(NAME, at.getString(R.string.ring), NotificationManager.IMPORTANCE_HIGH).apply { setSound(null, null) })
        val hear = IntentFilter(FOUND)
        if (Build.VERSION.SDK_INT >= 33) at.registerReceiver(found, hear, Context.RECEIVER_NOT_EXPORTED) else @Suppress("UnspecifiedRegisterReceiverFlag") at.registerReceiver(found, hear)
        val stop = PendingIntent.getBroadcast(at, 0, Intent(FOUND).setPackage(at.packageName), PendingIntent.FLAG_IMMUTABLE)
        told.notify(1, Notification.Builder(at, NAME).setSmallIcon(R.drawable.ic_bell).setContentTitle(at.getString(R.string.searched)).setContentText(at.getString(R.string.searchedHow))
            .setContentIntent(stop).setDeleteIntent(stop).setAutoCancel(true).setCategory(Notification.CATEGORY_ALARM).build())
    }

    fun stop() {
        val p = player ?: return
        player = null
        main.removeCallbacks(end)
        runCatching { p.stop() }
        p.release()
        runCatching { sound.setStreamVolume(AudioManager.STREAM_ALARM, before, 0) }
        at.unregisterReceiver(found)
        told.cancel(1)
    }

    private companion object {
        const val NAME = "ring"
        const val FOUND = "eu.liteaura.phone.FOUND"
    }
}

/**
 * The clipboard, shared with the computer's. Android lets an app read it only while it is in
 * front, and tells the user each time: it is read only when something new is there, and a
 * password never.
 */
class Clip(private val at: Context, private val link: Link) {
    private val board = at.getSystemService(ClipboardManager::class.java)
    /** The app is in front. */
    var front = false
    private var had = ""
    private var time = 0L

    init { board.addPrimaryClipChangedListener { offer() } }

    fun offer() {
        if (!front || !link.here || !link.wishes.clip) return
        val d = board.primaryClipDescription ?: return
        if (d.timestamp == time || !d.hasMimeType("text/*") || d.extras?.getBoolean("android.content.extra.IS_SENSITIVE") == true) return
        time = d.timestamp
        val text = board.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString() ?: return
        if (text.isBlank() || text == had || text.toByteArray().size > MOST) return
        had = text
        link.say("do" to "clip", "text" to text)
    }

    fun take(text: String) {
        if (text == had) return
        had = text
        board.setPrimaryClip(ClipData.newPlainText(null, text))
        time = board.primaryClipDescription?.timestamp ?: time
    }

    private companion object { const val MOST = 8000 }
}
