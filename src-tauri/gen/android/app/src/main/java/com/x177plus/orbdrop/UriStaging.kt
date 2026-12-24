package com.x177plus.orbdrop

import android.content.Context
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import app.tauri.plugin.JSObject
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.UUID

/**
 * 系统 URI（`content://` / SAF）→ 应用缓存里的暂存文件。
 *
 * 两条路共用这一份：
 * - 会话里那颗「＋」的系统选择器（`PickFilePlugin`）；
 * - 相册 / 文件管理器的系统分享（`ShareTargetPlugin`）。
 *
 * 两边拿到的都是别的应用授权的 URI，而推送与图片消息只认本机**真实路径**；字节原样拷过来
 * （不解码、不压缩，EXIF 与原始格式不变），落点 `cacheDir/pick/`（应用私有缓存，且不在自家
 * 数据目录那棵子树里 —— 那棵子树会被 `unsafe::is_own_data_path` 当场拒掉推送）。
 *
 * 每一句会端到界面的报错（`invoke.reject` / 抛出的异常）都按"给人看"写：它会在移动端变成一条 toast。
 */
internal object UriStaging {

    /** 后端 `paste::mime_of` 认得的那几个扩展名（那边认不出来的一律拒），两处必须同一份。 */
    val IMAGE_EXTS = setOf("png", "jpg", "jpeg", "gif", "webp", "bmp", "avif")

    /** provider 的 `openInputStream` 一次读大块比逐 8 KB 少很多往返。 */
    const val COPY_BUFFER = 64 * 1024

    /**
     * 一个 URI → 缓存里的一份文件：拷字节、量大小、把真实名字带上。
     *
     * 名字取系统给的那一个（`OpenableColumns.DISPLAY_NAME`）—— 会话里那条气泡、对端落盘的那份
     * 都写它，用户一眼认得出"这是我刚发的那张图/那份表格"。`SIZE` 只当参考（有些 provider 不给
     * 或给 0），**交回界面的大小一律以拷好的那份文件为准**。
     */
    fun copyToCache(context: Context, uri: Uri): JSObject {
        val resolver = context.contentResolver
        val mime = resolver.getType(uri)
        val (rawName, _) = metaOf(context, uri)
        val dir = File(context.cacheDir, "pick")
        if (!dir.exists() && !dir.mkdirs()) {
            throw IllegalStateException(context.getString(R.string.pick_cache_dir_failed, dir.absolutePath))
        }
        val name = uniqueName(dir, stagedName(rawName, mime))
        val out = File(dir, name)
        val input = resolver.openInputStream(uri)
            ?: throw IllegalArgumentException(context.getString(R.string.pick_read_failed, uri.toString()))
        input.use { ins ->
            out.outputStream().use { outs -> ins.copyTo(outs, COPY_BUFFER) }
        }
        if (out.length() <= 0L) {
            out.delete()
            throw IllegalArgumentException(context.getString(R.string.pick_empty, stagedName(rawName, mime)))
        }
        val obj = JSObject()
        obj.put("path", out.absolutePath)
        obj.put("name", name)
        obj.put("size", out.length())
        obj.put("mime", mime ?: "")
        obj.put("isDir", false)
        obj.put("skipped", 0)
        return obj
    }

    /** `DISPLAY_NAME` 与 `SIZE`（provider 不给就是空名 / 0）。 */
    fun metaOf(context: Context, uri: Uri): Pair<String, Long> {
        var name = ""
        var size = 0L
        val cols = arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
        context.contentResolver.query(uri, cols, null, null, null)?.use { c ->
            if (c.moveToFirst()) {
                val ni = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (ni >= 0 && !c.isNull(ni)) name = c.getString(ni) ?: ""
                val si = c.getColumnIndex(OpenableColumns.SIZE)
                if (si >= 0 && !c.isNull(si)) size = c.getLong(si)
            }
        }
        return name to size
    }

    /** 一个 URI 的 `DISPLAY_NAME`（provider 不给就是空串）。目录根的名字就走这里。 */
    fun displayNameOf(context: Context, uri: Uri): String {
        val cols = arrayOf(DocumentsContract.Document.COLUMN_DISPLAY_NAME)
        return try {
            context.contentResolver.query(uri, cols, null, null, null)?.use { c ->
                if (!c.moveToFirst()) {
                    ""
                } else {
                    val i = c.getColumnIndex(DocumentsContract.Document.COLUMN_DISPLAY_NAME)
                    if (i >= 0 && !c.isNull(i)) c.getString(i) ?: "" else ""
                }
            } ?: ""
        } catch (_: Exception) {
            ""
        }
    }

    /**
     * 这次失败是不是"存储空间不够"。这种错误不能按"跳过这一项"处理：后面的每一项都会同样
     * 失败，最后只会剩半棵目录。消息通常是 `ENOSPC` / `No space left on device`。
     */
    fun isNoSpace(e: Throwable): Boolean {
        var cur: Throwable? = e
        while (cur != null) {
            val msg = cur.message.orEmpty()
            if (msg.contains("ENOSPC", ignoreCase = true) || msg.contains("No space left", ignoreCase = true)) {
                return true
            }
            cur = cur.cause
        }
        return false
    }

    /**
     * 暂存文件叫什么。
     *
     * 净化：路径分隔符与控制字符换成下划线（名字是**别的应用给的**，不能让它拼出目录来 ——
     * 落点始终是上面那个 `pick/`）、去掉首尾的点与空白（`..` / `.hidden` 这类名字在别的工具里
     * 会变成别的东西）、空名兜一个带时间戳的。
     *
     * **扩展名那一档是图片专有的**：一条图片消息要能在两端都读得出来，落盘的扩展名必须落在
     * `paste::mime_of` 那份名单里（png/jpg/jpeg/gif/webp/bmp/avif）—— 不在名单里的（真机上的
     * `IMG_20261014.heic`、`screenshot.qoi`……）按 URI 声明的 MIME 换一个，MIME 也说不上来就按
     * png。这与 `PasteImagePlugin.extOf` 是同一条取舍：扩展名只是"让这条路先走通"，真解不出来
     * 的那一层会如实说读不出来。**文件那一档不动名字**：推送本来就是"用户要发什么就发什么"，
     * 对端落盘用的也是同一个名字。
     *
     * `fallback` 只决定空名兜底的前缀（文件是「文件-…」、目录是「文件夹-…」）：目录树里每一层
     * 都可能遇到 provider 不给名字的项，两档兜底混用会让用户分不清那是什么。
     */
    fun stagedName(raw: String, mime: String?, fallback: String = "文件"): String {
        val clean = raw
            .replace('\u0000', ' ')
            .replace('/', '_')
            .replace('\\', '_')
            .trim()
            .trimStart('.')
            .trim()
        if (clean.isEmpty()) return "$fallback-${stamp()}-${UUID.randomUUID().toString().take(4)}"
        if (!mime.orEmpty().startsWith("image/")) return clean
        val dot = clean.lastIndexOf('.')
        val base = if (dot > 0) clean.substring(0, dot) else clean
        val current = if (dot > 0) clean.substring(dot + 1).lowercase(Locale.US) else ""
        return "$base.${imageExt(current, mime)}"
    }

    /** 认得的图片扩展名原样保留；认不出按 MIME 映射；都不行落 png（与 `PasteImagePlugin.extOf` 同一份名单）。 */
    private fun imageExt(current: String, mime: String?): String {
        if (IMAGE_EXTS.contains(current)) return current
        return when (mime?.lowercase(Locale.US)?.substringBefore(';')?.trim()) {
            "image/jpeg" -> "jpg"
            "image/gif" -> "gif"
            "image/webp" -> "webp"
            "image/bmp", "image/x-ms-bmp" -> "bmp"
            "image/avif" -> "avif"
            "image/png" -> "png"
            else -> extFromMime(mime?.lowercase(Locale.US)?.substringBefore(';')?.trim(), "png")
        }
    }

    /** 系统那份 MIME→扩展名表（认不出来用 `fallback`）。 */
    private fun extFromMime(mime: String?, fallback: String): String {
        if (mime == null) return fallback
        return MimeTypeMap.getSingleton().getExtensionFromMimeType(mime) ?: fallback
    }

    /**
     * 同一个名字已经躺在暂存目录里时，插一个序号（`清单.xlsx` → `清单-1.xlsx`）。
     *
     * 缓存目录是"这次发的东西"的落脚点，同名覆盖等于**把用户刚选的那份换成另一份**：
     * 界面手里那条路径会指向新字节，而他以为发的是第一份。
     */
    fun uniqueName(dir: File, name: String): String {
        if (!File(dir, name).exists()) return name
        val dot = name.lastIndexOf('.')
        val base = if (dot > 0) name.substring(0, dot) else name
        val ext = if (dot > 0) name.substring(dot) else ""
        for (i in 1 until 1000) {
            val candidate = "$base-$i$ext"
            if (!File(dir, candidate).exists()) return candidate
        }
        return "$base-${UUID.randomUUID().toString().take(4)}$ext"
    }

    private fun stamp(): String =
        SimpleDateFormat("yyyyMMdd-HHmmss", Locale.US).format(Date())
}
