package com.katya.eq.net

import android.content.Context
import com.katya.eq.core.EqCore
import com.katya.eq.core.IndexEntry
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL

/**
 * Сеть — только тут (системный HTTPS Android). Разбор индекса и профилей — в Rust.
 * Индекс AutoEq (~850 КБ, тысячи моделей) кэшируется на 7 дней; без сети работает по кэшу.
 */
object AutoEqClient {
    const val INDEX_URL = "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/INDEX.md"
    private const val MAX_BYTES = 8 * 1024 * 1024
    private const val CACHE_MS = 7L * 24 * 3600 * 1000

    suspend fun ensureIndex(ctx: Context, force: Boolean = false): Result<Int> = withContext(Dispatchers.IO) {
        runCatching {
            if (!force) {
                val n = EqCore.indexSize()
                if (n > 0) return@runCatching n
            }
            val f = File(ctx.filesDir, "autoeq_index.md")
            val fresh = f.exists() && System.currentTimeMillis() - f.lastModified() < CACHE_MS
            val text = if (fresh && !force) {
                f.readText()
            } else {
                try {
                    download(INDEX_URL).also { f.writeText(it) }
                } catch (e: IOException) {
                    if (f.exists()) f.readText() else throw IOException("Нет сети: не удалось скачать базу AutoEq (${e.message})")
                }
            }
            val r = EqCore.indexLoad(text)
            if (!r.ok) throw IOException(r.error)
            r.obj?.optInt("count") ?: 0
        }
    }

    suspend fun fetchProfile(entry: IndexEntry): Result<List<Pair<Float, Float>>> = withContext(Dispatchers.IO) {
        runCatching { download(entry.url) }.mapCatching { EqCore.parseProfile(it).getOrThrow() }
    }

    fun download(url: String): String {
        val c = URL(url).openConnection() as HttpURLConnection
        try {
            c.connectTimeout = 10_000
            c.readTimeout = 20_000
            c.instanceFollowRedirects = true
            c.setRequestProperty("User-Agent", "KatyaEQ/1.0 (Android)")
            val code = c.responseCode
            if (code != 200) throw IOException("HTTP $code")
            c.inputStream.use { input ->
                val out = ByteArrayOutputStream()
                val buf = ByteArray(16 * 1024)
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    out.write(buf, 0, n)
                    if (out.size() > MAX_BYTES) throw IOException("Слишком большой ответ")
                }
                return out.toString("UTF-8")
            }
        } finally {
            c.disconnect()
        }
    }
}
