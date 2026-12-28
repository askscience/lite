package eu.liteaura.phone

import android.graphics.Typeface
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.method.LinkMovementMethod
import android.text.style.ForegroundColorSpan
import android.text.style.StrikethroughSpan
import android.text.style.StyleSpan
import android.text.style.TypefaceSpan
import android.text.style.URLSpan
import android.view.View
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TableLayout
import android.widget.TableRow

/** The formatted text a model writes, as views. What it does not know stays as written. */
class Md(private val look: Look) {
    private val inline = Regex("""`([^`\n]+)`|\*\*(.+?)\*\*|__(.+?)__|~~(.+?)~~|(?<![\w*])\*([^*\s][^*\n]*?)\*(?!\w)|\[([^\]\n]+)]\((https?://[^\s)]+)\)|(https?://[^\s<>)\]]+)""")
    private val item = Regex("""^(\s*)([-*+]|\d+[.)])\s+(.*)$""")
    private val rule = Regex("""^\s*\|?[\s:|-]*-[\s:|-]*\|?\s*$""")

    fun views(s: String): List<View> {
        val out = ArrayList<View>()
        val lines = s.trim().lines()
        val para = ArrayList<CharSequence>()
        fun flush() {
            if (para.isEmpty()) return
            val t = SpannableStringBuilder()
            para.forEachIndexed { i, l -> if (i > 0) t.append('\n'); t.append(l) }
            para.clear()
            out.add(text(t))
        }
        var i = 0
        while (i < lines.size) {
            val l = lines[i]
            val trimmed = l.trim()
            when {
                trimmed.startsWith("```") -> {
                    flush()
                    val from = ++i
                    while (i < lines.size && !lines[i].trim().startsWith("```")) i++
                    out.add(code(lines.subList(from, i).joinToString("\n")))
                }
                trimmed.isEmpty() -> flush()
                trimmed.startsWith("#") && trimmed.trimStart('#').startsWith(" ") -> {
                    flush()
                    val deep = trimmed.takeWhile { it == '#' }.length
                    out.add(look.words(spans(trimmed.trimStart('#').trim()), if (deep == 1) 21 else if (deep == 2) 19 else 17, look.text, 700))
                }
                l.contains('|') && i + 1 < lines.size && lines[i + 1].contains('|') && rule.matches(lines[i + 1]) -> {
                    flush()
                    val rows = arrayListOf(cells(l))
                    i += 2
                    while (i < lines.size && lines[i].contains('|')) rows.add(cells(lines[i++]))
                    i--
                    out.add(table(rows))
                }
                trimmed == "---" || trimmed == "***" -> {
                    flush()
                    out.add(View(look.at).apply { setBackgroundColor(look.soft2); layoutParams = LinearLayout.LayoutParams(-1, look.dp(1)) })
                }
                item.matches(l) -> {
                    flush()
                    val (deep, mark, words) = item.find(l)!!.destructured
                    val row = look.row(8, look.words(if (mark[0].isDigit()) mark else "•", 16, look.accent, 600), text(spans(words)).wide())
                    row.gravity = android.view.Gravity.TOP
                    row.setPadding(look.dp(4 + 8 * minOf(deep.length, 8) / 2), 0, 0, 0)
                    out.add(row)
                }
                trimmed.startsWith(">") -> { flush(); out.add(text(spans(trimmed.trimStart('>', ' '))).apply { setTextColor(look.muted); setPadding(look.dp(14), 0, 0, 0) }) }
                else -> para.add(spans(l))
            }
            i++
        }
        flush()
        return out
    }

    private fun text(s: CharSequence) = look.words(s, 16).apply {
        setLineSpacing(0f, 1.18f)
        setTextIsSelectable(true)
        if (s is Spanned && s.getSpans(0, s.length, URLSpan::class.java).isNotEmpty()) { movementMethod = LinkMovementMethod.getInstance(); setLinkTextColor(look.accent) }
    }

    private fun spans(s: String): CharSequence {
        val out = SpannableStringBuilder()
        var at = 0
        for (m in inline.findAll(s)) {
            out.append(s, at, m.range.first)
            at = m.range.last + 1
            val g = m.groupValues
            val from = out.length
            fun put(t: CharSequence, vararg spans: Any) { out.append(t); spans.forEach { out.setSpan(it, from, out.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE) } }
            when {
                g[1].isNotEmpty() -> put(g[1], TypefaceSpan("monospace"), ForegroundColorSpan(look.accent))
                g[2].isNotEmpty() -> put(spans(g[2]), StyleSpan(Typeface.BOLD))
                g[3].isNotEmpty() -> put(spans(g[3]), StyleSpan(Typeface.BOLD))
                g[4].isNotEmpty() -> put(g[4], StrikethroughSpan())
                g[5].isNotEmpty() -> put(spans(g[5]), StyleSpan(Typeface.ITALIC))
                g[7].isNotEmpty() -> put(g[6], URLSpan(g[7]))
                else -> put(g[8], URLSpan(g[8]))
            }
        }
        out.append(s, at, s.length)
        return out
    }

    fun code(s: String): View = HorizontalScrollView(look.at).apply {
        background = look.shape(look.soft, 14)
        isHorizontalScrollBarEnabled = false
        addView(look.words(s, 13.5f).apply {
            typeface = Typeface.MONOSPACE
            setPadding(look.dp(14), look.dp(12), look.dp(14), look.dp(12))
            setTextIsSelectable(true)
        })
    }

    private fun cells(l: String) = l.trim().trim('|').split('|').map { it.trim() }

    private fun table(rows: List<List<String>>): View = HorizontalScrollView(look.at).apply {
        background = look.shape(look.soft, 14)
        isHorizontalScrollBarEnabled = false
        addView(TableLayout(look.at).apply {
            setPadding(look.dp(8), look.dp(6), look.dp(8), look.dp(6))
            rows.forEachIndexed { n, r ->
                addView(TableRow(look.at).apply {
                    r.forEach { c -> addView(look.words(spans(c), 14.5f, if (n == 0) look.muted else look.text, if (n == 0) 600 else 400).apply { maxWidth = look.dp(240); setPadding(look.dp(8), look.dp(6), look.dp(8), look.dp(6)) }) }
                })
            }
        })
    }
}
