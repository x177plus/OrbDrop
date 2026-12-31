package com.x177plus.orbdrop

import android.Manifest
import android.content.ContentUris
import android.content.Context
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.DocumentsContract
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import app.tauri.plugin.JSObject
import java.io.File
import java.io.InputStream
import java.io.RandomAccessFile
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.UUID

/**
 * vivo 配对 MP4 查询用的媒体读权限别名（三个入口插件的 `@TauriPlugin(permissions=...)` 共用）。
 * API 33+ 别名同时含 `READ_MEDIA_IMAGES`（照片选择器 URI 只有脱敏名，需要按 `_id` 查回
 * 真实的 `DISPLAY_NAME/RELATIVE_PATH/SIZE`）与 `READ_MEDIA_VIDEO`（按名查兄弟 MP4）。
 */
internal const val PAIRED_VIDEO_PERMISSION_ALIAS = "pairedVideo"
internal const val PAIRED_VIDEO_PERMISSION_ALIAS_LEGACY = "pairedVideoLegacy"

/** 权限申请回调找不到对应挂起结果（已被新请求顶替或已了结）时给界面的可读错误。 */
internal const val STALE_PENDING_MESSAGE = "选择结果已失效，请重试"

/** 按系统版本选别名：API 33+ `READ_MEDIA_IMAGES` + `READ_MEDIA_VIDEO`，更老 `READ_EXTERNAL_STORAGE`。 */
internal fun pairedVideoPermissionAlias(): String =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        PAIRED_VIDEO_PERMISSION_ALIAS
    } else {
        PAIRED_VIDEO_PERMISSION_ALIAS_LEGACY
    }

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

    /** vivo 配对 MP4 单文件大小上限（与 Rust 侧 `MAX_VIVO_MP4_BYTES` 一致）。 */
    private const val MAX_VIVO_MP4_BYTES = 64L * 1024 * 1024

    /** 单次查询最多拷贝的候选数。 */
    private const val MAX_VIVO_VIDEO_CANDIDATES = 8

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
        // 照片选择器 URI 的 `DISPLAY_NAME` 是脱敏的 `<pickerId>.jpg`：有 READ_MEDIA_IMAGES 时
        // 在拷字节前按末尾 `_id` 查回 MediaStore 真实名用于暂存命名与返回名（无权限/查不到保持
        // 原脱敏名；拷完若 SIZE 与实拷字节不符则退回脱敏名，不把别人的真实名安到这份字节上）。
        val pickerRec = pickerMediaId(uri)?.let { pickerImageRecord(context, it) }
        val nameSource = pickerRec?.name?.takeIf { it.isNotBlank() } ?: rawName
        var name = uniqueName(dir, stagedName(nameSource, mime))
        var out = File(dir, name)
        val input = resolver.openInputStream(uri)
            ?: throw IllegalArgumentException(context.getString(R.string.pick_read_failed, uri.toString()))
        input.use { ins ->
            out.outputStream().use { outs -> ins.copyTo(outs, COPY_BUFFER) }
        }
        if (out.length() <= 0L) {
            out.delete()
            throw IllegalArgumentException(context.getString(R.string.pick_empty, name))
        }
        if (pickerRec != null && pickerRec.size > 0L && pickerRec.size != out.length()) {
            val fallback = uniqueName(dir, stagedName(rawName, mime))
            val renamed = File(dir, fallback)
            if (out.renameTo(renamed)) {
                out = renamed
                name = fallback
            }
        }
        // vivo 双文件实况（JPG + 同目录同 stem MP4）：尽力把配对的 MP4 也拷到同目录同 stem，
        // 供 Rust 侧 `live_materialize_paired` 配对合成；任何失败都静默跳过，不影响普通选图/分享。
        copyPairedVivoVideo(context, uri, out)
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
     * vivo 双文件实况（≤ X200 系列，如 vivo S18 / V2323A）：相机把 JPEG 与同目录同 stem 的
     * MP4 作为两条独立 MediaStore 记录保存，两个文件尾部都带 `cameralbum!` 配对块与同一个
     * JSON livephoto ID（没有 XMP/MPF/追加 MP4）。系统选择器/分享/粘贴只给 JPG 那一个 URI 的
     * 读授权，原生也只拷了 JPG；Rust 侧按同目录同 stem 找不到 `.mp4`。这里在拷完 JPG 后尽力
     * 查出并拷贝配对的 MP4，落到与 JPG 相同的 stem（`<jpg stem>.mp4`），并用 livephoto ID 复核。
     *
     * 只在 JPG 尾部确实带 vivo 配对标记（`cameralbum!` + `live_photo` JSON ID）时才查询；
     * 查询/权限/拷贝任何异常或找不到都静默跳过 —— 普通图片与其他品牌行为完全不变。
     *
     * 未授予媒体读权限时直接跳过（由调用插件在 [`needsPairedVideoPermission`] 命中时按需申请，
     * 回调允许后再对本批 JPG 重试本方法）；这里只做已授权后的查询与拷贝。
     */
    fun copyPairedVivoVideo(context: Context, srcUri: Uri, jpg: File) {
        try {
            // 按文件头 JPEG 魔数（FF D8）门控而不是扩展名：粘贴 MIME 缺失时暂存名可能是
            // `图片-xxx.png`，但字节仍是 JPEG（配对只看内容）。
            if (!isJpegFile(jpg)) return
            if (!canQueryPairedVideos(context)) return
            val jpgId = vivoLivePhotoId(jpg) ?: return
            val location = mediaLocation(context, srcUri, jpg.length()) ?: return
            val displayName = location.first
            val relPath = location.second
            val dot = displayName.lastIndexOf('.')
            val stem = if (dot > 0) displayName.substring(0, dot) else displayName
            if (stem.isBlank()) return
            val dir = jpg.parentFile ?: return
            // 不覆盖暂存目录里已有的同名文件：占用时换一个不冲突的落点，失败只清 tmp。
            val dest = File(dir, uniqueName(dir, jpg.nameWithoutExtension + ".mp4"))
            val candidates = candidateVideoUris(context, relPath, arrayOf("$stem.mp4", "$stem.MP4"))
            if (candidates.isEmpty()) return
            val resolver = context.contentResolver
            for (uri in candidates) {
                val tmp = File(dir, ".${dest.name}-${UUID.randomUUID().toString().take(8)}.tmp")
                try {
                    val copied = try {
                        val ins = resolver.openInputStream(uri)
                        if (ins == null) {
                            false
                        } else {
                            ins.use { copyBounded(it, tmp, MAX_VIVO_MP4_BYTES) }
                        }
                    } catch (_: Exception) {
                        false
                    }
                    if (!copied) continue
                    if (!vivoTailMatches(tmp, jpgId)) continue
                    if (dest.exists()) continue
                    if (tmp.renameTo(dest)) return
                } catch (_: Exception) {
                    // 无权限 / 读失败：试下一个候选
                } finally {
                    if (tmp.exists()) tmp.delete()
                }
            }
        } catch (_: Throwable) {
            // 配对是尽力而为：任何异常都不能让普通选图/分享失败
        }
    }

    /**
     * 这份暂存 JPG 是否带 vivo 配对标记（`cameralbum!` + `live_photo` + 合法 JSON livephoto ID）。
     * 插件据此决定是否需要在拷完 JPG 后申请媒体读权限并重试配对拷贝。
     */
    fun isVivoPairedJpg(file: File): Boolean {
        if (!isJpegFile(file)) return false
        return vivoLivePhotoId(file) != null
    }

    /**
     * 拷完 JPG 后是否还缺配对权限：确有 vivo 配对尾、但当前既无「所有文件访问」也无对应
     * 媒体读权限（`copyToCache` 里的首次 `copyPairedVivoVideo` 已静默跳过）。
     */
    fun needsPairedVideoPermission(context: Context, jpg: File): Boolean =
        !canQueryPairedVideos(context) && isVivoPairedJpg(jpg)

    /**
     * 配对 MP4 的媒体读权限前提：已授予「所有文件访问」（共享项那套 `SharedStorage.granted`），
     * 或已授予当前系统版本对应的媒体读权限（API 33+ **同时**具备 `READ_MEDIA_IMAGES` 与
     * `READ_MEDIA_VIDEO`：前者按 `_id` 查回照片选择器 URI 的真实文件名/路径，后者按名查兄弟
     * MP4 / 旧版 `READ_EXTERNAL_STORAGE`）。未授权时入口插件按需申请（见
     * `pairedVideoPermissionAlias`），拒绝后保持原行为（跳过配对、普通图片照常发送）。
     */
    fun canQueryPairedVideos(context: Context): Boolean {
        if (SharedStorage.granted()) return true
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            context.checkSelfPermission(Manifest.permission.READ_MEDIA_IMAGES) ==
                PackageManager.PERMISSION_GRANTED &&
                context.checkSelfPermission(Manifest.permission.READ_MEDIA_VIDEO) ==
                PackageManager.PERMISSION_GRANTED
        } else {
            context.checkSelfPermission(Manifest.permission.READ_EXTERNAL_STORAGE) ==
                PackageManager.PERMISSION_GRANTED
        }
    }

    /**
     * 源 URI 的 `(DISPLAY_NAME, RELATIVE_PATH)`。
     *
     * 系统照片选择器（`ACTION_PICK_IMAGES`）给的 `content://media/picker/.../media/<id>` URI
     * 把 `DISPLAY_NAME` 脱敏成 `<id>.jpg`、且不给 `RELATIVE_PATH` —— 这是假名，拿它查兄弟
     * MP4 永远 0 行。实测 picker 末尾的 id 就是 `MediaStore.Images` 的 `_id`，先按 `_id`
     * 查回真实 `DISPLAY_NAME/RELATIVE_PATH/SIZE`（需要 `READ_MEDIA_IMAGES`），并用 `SIZE`
     * 与已暂存 JPG 的字节数核对；查不到或不一致再回退对 `srcUri` 的原有查询。
     *
     * 非 picker URI（文件选择器/分享/粘贴）保持原逻辑：带 `RELATIVE_PATH` 优先，拿不到
     * （或 API < 29 没有该列）返回 `name to ""`，由 `candidateVideoUris` 回退到只按
     * `DISPLAY_NAME` 查候选并用 livephoto ID 复核；带 `RELATIVE_PATH` 查询 0 行时同样回退
     * 只按 `DISPLAY_NAME` 再查一遍；连 `DISPLAY_NAME` 都拿不到才返回 null。
     */
    private fun mediaLocation(context: Context, uri: Uri, expectedSize: Long = 0L): Pair<String, String>? {
        val resolver = context.contentResolver
        val pickerId = pickerMediaId(uri)
        if (pickerId != null) {
            val fromPicker = pickerImageLocation(context, pickerId, expectedSize)
            if (fromPicker != null) return fromPicker
        }
        // 优先带 RELATIVE_PATH：拿到时能把候选收窄到同目录并优先命中。
        try {
            val cols = arrayOf(OpenableColumns.DISPLAY_NAME, MediaStore.MediaColumns.RELATIVE_PATH)
            val cursor = resolver.query(uri, cols, null, null, null)
            if (cursor != null) {
                cursor.use { c ->
                    if (c.moveToFirst()) {
                        val ni = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                        val name = if (ni >= 0 && !c.isNull(ni)) c.getString(ni) ?: "" else ""
                        val ri = c.getColumnIndex(MediaStore.MediaColumns.RELATIVE_PATH)
                        val rel = if (ri >= 0 && !c.isNull(ri)) (c.getString(ri) ?: "").trim() else ""
                        if (name.isNotBlank()) return name to rel
                    }
                }
            }
        } catch (_: Exception) {
            // 非 MediaStore provider / 照片选择器不认 RELATIVE_PATH：回退只查 DISPLAY_NAME。
        }
        try {
            val cols = arrayOf(OpenableColumns.DISPLAY_NAME)
            val cursor = resolver.query(uri, cols, null, null, null)
            if (cursor != null) {
                cursor.use { c ->
                    if (c.moveToFirst()) {
                        val ni = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                        val name = if (ni >= 0 && !c.isNull(ni)) c.getString(ni) ?: "" else ""
                        if (name.isNotBlank()) return name to ""
                    }
                }
            }
        } catch (_: Exception) {
            // provider 连 DISPLAY_NAME 都不给：放弃配对。
        }
        return null
    }

    /**
     * 照片选择器 URI 的 `_id`：`content://media/picker/<user>/<provider>/media/<id>`。
     * 仅 authority == "media" 且 pathSegments 含 "picker" 且末段是数字时识别，其余返回 null。
     */
    private fun pickerMediaId(uri: Uri): Long? {
        if (uri.authority != "media") return null
        if (!uri.pathSegments.contains("picker")) return null
        return uri.lastPathSegment?.toLongOrNull()
    }

    /** `MediaStore.Images` 里一条照片记录（真实显示名 / 相对路径 / 字节数）。 */
    private data class PickerImageRecord(val name: String, val relPath: String, val size: Long)

    /**
     * 按照片选择器 URI 末尾的 `_id` 查 `MediaStore.Images` 拿回真实 `(DISPLAY_NAME, RELATIVE_PATH)`。
     * `SIZE` 与已暂存 JPG 字节数不一致时视为不可信、返回 null（调用方回退原 URI 查询）。
     */
    private fun pickerImageLocation(context: Context, id: Long, expectedSize: Long): Pair<String, String>? {
        val rec = pickerImageRecord(context, id) ?: return null
        if (expectedSize > 0L && rec.size > 0L && rec.size != expectedSize) return null
        return rec.name to rec.relPath
    }

    /** 按照片选择器 URI 末尾的 `_id` 查 `MediaStore.Images` 的真实名/相对路径/大小（需要 READ_MEDIA_IMAGES）。 */
    private fun pickerImageRecord(context: Context, id: Long): PickerImageRecord? {
        val base = MediaStore.Images.Media.EXTERNAL_CONTENT_URI
        val cols = arrayOf(
            MediaStore.MediaColumns.DISPLAY_NAME,
            MediaStore.MediaColumns.RELATIVE_PATH,
            MediaStore.MediaColumns.SIZE,
        )
        try {
            val cursor = context.contentResolver.query(
                base,
                cols,
                "${MediaStore.MediaColumns._ID}=?",
                arrayOf(id.toString()),
                null,
            ) ?: return null
            cursor.use { c ->
                if (!c.moveToFirst()) return null
                val ni = c.getColumnIndex(MediaStore.MediaColumns.DISPLAY_NAME)
                val name = if (ni >= 0 && !c.isNull(ni)) c.getString(ni) ?: "" else ""
                val ri = c.getColumnIndex(MediaStore.MediaColumns.RELATIVE_PATH)
                val rel = if (ri >= 0 && !c.isNull(ri)) (c.getString(ri) ?: "").trim() else ""
                val si = c.getColumnIndex(MediaStore.MediaColumns.SIZE)
                val size = if (si >= 0 && !c.isNull(si)) c.getLong(si) else 0L
                if (name.isBlank()) return null
                return PickerImageRecord(name, rel, size)
            }
        } catch (_: Exception) {
            return null
        }
    }

    /**
     * MediaStore.Video 里找同 stem MP4：有 `RELATIVE_PATH` 时按
     * `RELATIVE_PATH + DISPLAY_NAME` 收窄；拿不到相对路径时只按 `DISPLAY_NAME`
     * 查候选（拷完由 `vivoTailMatches` 的 livephoto ID 复核），均跳过 >64 MiB 候选。
     */
    private fun candidateVideoUris(context: Context, relPath: String, names: Array<String>): List<Uri> {
        val resolver = context.contentResolver
        val base = MediaStore.Video.Media.EXTERNAL_CONTENT_URI
        val projection = arrayOf(MediaStore.MediaColumns._ID, MediaStore.MediaColumns.SIZE)
        val out = ArrayList<Uri>()
        if (relPath.isNotBlank()) {
            for (name in names) {
                queryVideoCandidates(
                    resolver,
                    base,
                    projection,
                    "${MediaStore.MediaColumns.RELATIVE_PATH}=? AND ${MediaStore.MediaColumns.DISPLAY_NAME}=?",
                    arrayOf(relPath, name),
                    out,
                )
                if (out.isNotEmpty()) return out
            }
        }
        // 带 RELATIVE_PATH 查不到（或本来就没有相对路径）：回退只按 DISPLAY_NAME 查一遍；
        // 拷完仍由 `vivoTailMatches` 的 livephoto ID 复核。
        for (name in names) {
            queryVideoCandidates(
                resolver,
                base,
                projection,
                "${MediaStore.MediaColumns.DISPLAY_NAME}=?",
                arrayOf(name),
                out,
            )
            if (out.isNotEmpty()) return out
        }
        return out
    }

    /** 按给定条件查询 MediaStore.Video 候选：过滤 >64 MiB、候选总数封顶 `MAX_VIVO_VIDEO_CANDIDATES`。 */
    private fun queryVideoCandidates(
        resolver: android.content.ContentResolver,
        base: Uri,
        projection: Array<String>,
        selection: String,
        args: Array<String>,
        out: ArrayList<Uri>,
    ) {
        try {
            val c = resolver.query(base, projection, selection, args, null)
            if (c != null) {
                c.use { cur ->
                    val idI = cur.getColumnIndex(MediaStore.MediaColumns._ID)
                    val sizeI = cur.getColumnIndex(MediaStore.MediaColumns.SIZE)
                    while (cur.moveToNext() && out.size < MAX_VIVO_VIDEO_CANDIDATES) {
                        if (idI < 0) continue
                        val size = if (sizeI >= 0 && !cur.isNull(sizeI)) cur.getLong(sizeI) else 0L
                        if (size > MAX_VIVO_MP4_BYTES) continue
                        out.add(ContentUris.withAppendedId(base, cur.getLong(idI)))
                    }
                }
            }
        } catch (_: Exception) {
            // 无权限 / 列缺失：跳过
        }
    }

    /** 有界拷贝：超过 `limit` 字节立即中止并返回 false（调用方负责删除临时文件）。 */
    private fun copyBounded(input: InputStream, out: File, limit: Long): Boolean {
        var total = 0L
        val buf = ByteArray(COPY_BUFFER)
        out.outputStream().use { outs ->
            while (true) {
                val n = input.read(buf)
                if (n < 0) break
                if (n == 0) continue
                total += n
                if (total > limit) return false
                outs.write(buf, 0, n)
            }
        }
        return total > 0L
    }

    /** 读文件尾 ≤16 KiB：vivo JPG 尾要求 `cameralbum!` + `live_photo` + JSON ID。 */
    private fun vivoLivePhotoId(file: File): String? {
        val text = tailText(file) ?: return null
        if (!text.contains("cameralbum!") || !text.contains("live_photo")) return null
        return vivoJsonId(text)
    }

    /** vivo MP4 尾要求 `cameralbum!`，并带与 JPG 相同的 livephoto ID（JSON 字段或原始 ID 字节）。 */
    private fun vivoTailMatches(file: File, id: String): Boolean {
        val text = tailText(file) ?: return false
        if (!text.contains("cameralbum!")) return false
        val other = vivoJsonId(text)
        return if (other != null) other == id else vivoRawIdMatches(text, id)
    }

    /**
     * 原始 ID 字节匹配（与 Rust 侧 `vivo_raw_id_matches` 同一规则）：要求 ID 长度 ≥16 且出现
     * 位置前后不是 `[A-Za-z0-9_-]`，避免短 ID / 更长 ID 子串误配。
     */
    private fun vivoRawIdMatches(text: String, id: String): Boolean {
        if (id.length < 16) return false
        fun token(c: Char): Boolean =
            c in 'A'..'Z' || c in 'a'..'z' || c in '0'..'9' || c == '_' || c == '-'
        var from = 0
        while (from + id.length <= text.length) {
            val at = text.indexOf(id, from, ignoreCase = true)
            if (at < 0 || at + id.length > text.length) return false
            val beforeOk = at == 0 || !token(text[at - 1])
            val after = at + id.length
            val afterOk = after >= text.length || !token(text[after])
            if (beforeOk && afterOk) return true
            from = at + 1
        }
        return false
    }

    /** 文件头两字节是否为 JPEG 魔数 `FF D8`（配对入口按内容判定，不看扩展名）。 */
    private fun isJpegFile(file: File): Boolean {
        if (file.length() < 2L) return false
        return try {
            RandomAccessFile(file, "r").use { raf ->
                val b0 = raf.read()
                val b1 = raf.read()
                b0 == 0xFF && b1 == 0xD8
            }
        } catch (_: Exception) {
            false
        }
    }

    private fun vivoJsonId(text: String): String? {
        val m = Regex("\"com\\.android\\.camera\\.livephoto\"\\s*:\\s*\"([A-Za-z0-9_-]+)\"").find(text)
        return m?.groupValues?.get(1)?.takeIf { it.isNotEmpty() && it.length <= 128 }
    }

    private fun tailText(file: File): String? {
        val len = file.length()
        if (len <= 0L) return null
        val want = minOf(len, 16L * 1024L).toInt()
        val buf = ByteArray(want)
        try {
            RandomAccessFile(file, "r").use { raf ->
                raf.seek(len - want)
                var off = 0
                while (off < want) {
                    val n = raf.read(buf, off, want - off)
                    if (n <= 0) break
                    off += n
                }
                if (off < want) return null
            }
        } catch (_: Exception) {
            return null
        }
        return String(buf, Charsets.ISO_8859_1)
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
