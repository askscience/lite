package eu.liteaura.phone

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import java.util.Locale

/**
 * The phone's ear and voice. What is said becomes words on the phone itself where Android can
 * do it there; the words come out with Android's voice.
 */
class Voice(private val main: Main) {
    interface Ear {
        fun level(of1: Float)
        fun partial(words: String)
        /** The end: what was said, or null. */
        fun said(words: String?)
    }

    private var hears: SpeechRecognizer? = null
    private var speaks: TextToSpeech? = null
    private var waits: Ear? = null
    val hearing get() = hears != null

    fun hear(ear: Ear) {
        quiet()
        deaf()
        if (main.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            waits = ear
            return main.requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), Main.HEAR)
        }
        val here = Build.VERSION.SDK_INT >= 31 && SpeechRecognizer.isOnDeviceRecognitionAvailable(main)
        if (!here && !SpeechRecognizer.isRecognitionAvailable(main)) {
            main.say(R.string.noVoice)
            return ear.said(null)
        }
        val r = if (here && Build.VERSION.SDK_INT >= 31) SpeechRecognizer.createOnDeviceSpeechRecognizer(main) else SpeechRecognizer.createSpeechRecognizer(main)
        hears = r
        r.setRecognitionListener(object : RecognitionListener {
            private fun words(b: Bundle?) = b?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull()?.trim().orEmpty()
            private fun end(words: String?) { if (hears === r) { deaf(); ear.said(words) } }
            override fun onRmsChanged(db: Float) = ear.level(((db + 2) / 12).coerceIn(0f, 1f))
            override fun onPartialResults(b: Bundle?) { words(b).takeIf(String::isNotEmpty)?.let(ear::partial) }
            override fun onResults(b: Bundle?) = end(words(b).ifEmpty { null })
            override fun onError(code: Int) {
                // (The rest is silence, which needs no words.)
                if (code == SpeechRecognizer.ERROR_NETWORK || code == SpeechRecognizer.ERROR_NETWORK_TIMEOUT || code >= 12) main.say(R.string.noVoice)
                end(null)
            }
            override fun onReadyForSpeech(b: Bundle?) {}
            override fun onBeginningOfSpeech() {}
            override fun onBufferReceived(b: ByteArray?) {}
            override fun onEndOfSpeech() {}
            override fun onEvent(what: Int, b: Bundle?) {}
        })
        r.startListening(Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            .putExtra(RecognizerIntent.EXTRA_LANGUAGE, Locale.getDefault().toLanguageTag()).putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true))
    }

    /** The answer to the permission. */
    fun allowed(yes: Boolean) {
        val e = waits ?: return
        waits = null
        if (yes) hear(e) else e.said(null)
    }

    fun deaf() {
        hears?.destroy()
        hears = null
    }

    /** Says it aloud, then `done`; not when it was hushed. */
    fun speak(words: String, done: () -> Unit) {
        val go = { t: TextToSpeech ->
            t.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
                override fun onStart(id: String?) {}
                override fun onDone(id: String?) { if (id == LAST) main.runOnUiThread(done) }
                @Deprecated("The new one calls it") override fun onError(id: String?) {}
            })
            // A piece at a time: there is a longest one.
            val parts = words.chunked(TextToSpeech.getMaxSpeechInputLength() - 1)
            parts.forEachIndexed { i, p -> t.speak(p, if (i == 0) TextToSpeech.QUEUE_FLUSH else TextToSpeech.QUEUE_ADD, null, if (i == parts.lastIndex) LAST else "part") }
        }
        speaks?.let { return go(it) }
        var t: TextToSpeech? = null
        t = TextToSpeech(main) { how -> if (how == TextToSpeech.SUCCESS) main.runOnUiThread { t?.let { speaks = it; go(it) } } }
    }

    fun quiet() { speaks?.stop() }

    fun stop() {
        deaf()
        speaks?.shutdown()
        speaks = null
    }

    private companion object { const val LAST = "last" }
}
