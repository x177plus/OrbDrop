package com.x177plus.orbdrop

import android.app.Activity
import android.content.ContentValues
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.database.Cursor
import android.media.ExifInterface
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.util.Log
import android.webkit.MimeTypeMap
import androidx.activity.result.ActivityResult
import androidx.annotation.RequiresApi
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.text.ParsePosition
import java.text.SimpleDateFormat
import java.util.Locale
import java.util.SimpleTimeZone
import java.util.TimeZone

/**
 * 「把收件目录里的一份文件存进系统共享存储」在安卓上的落点（后端 `save_file_to_phone` 那条命令）。
 *
 * **为什么需要它**：本应用的收件、会话图片、粘贴/选择暂存全在应用私有数据目录里
 * （`dataDir/OrbDrop`，见 `config.rs::default_download_dir` 与 `lib.rs` 里写 `ORBDROP_DATA_DIR`
 * 那一段）—— 那个目录**别的应用看不到**：相册里搜不到收到的图，微信/邮件这类"挑一张图 / 挑一个
 * 文件"的选择器也挑不到它。`FileOpenPlugin` 解决的是"用别的应用**打开**这一份"，解决不了
 * "让别的应用**看见并拿去用**"。所以这里复制一份进系统媒体库 / 下载目录。
 *
 * **两条路，都免存储权限**：
 *
 * 1. Android 10（API 29）起直接写 `MediaStore`（`RELATIVE_PATH` + `IS_PENDING`）：不需要
 *    `WRITE_EXTERNAL_STORAGE`，也不需要用户点任何东西 —— 收件里那张图一按就出现在相册的
 *    `Pictures/OrbDrop` 里，视频进 `Movies/OrbDrop`，其余文件进 `Download/OrbDrop`。
 * 2. Android 9 及以下没有 `RELATIVE_PATH`，按路径写公共目录要 `WRITE_EXTERNAL_STORAGE`
 *    （运行时权限）；本应用一直不申请存储权限（见 `docs/p1-implementation.md` §44 里
 *    "不需要任何存储权限"那套取舍），所以这一档改开系统的「保存到」对话框
 *    （`ACTION_CREATE_DOCUMENT`，SAF）：用户自己挑落点，系统把那个 URI 的写授权随结果给我们，
 *    同样免权限。用户在对话框里按返回 = **取消**，回 `{saved:false}`，不是错误。
 *
 * **为什么不是"直接落到公共目录，收件也放那儿"**：分区存储下应用按路径写公共目录在
 * Android 11 起就不成立（要 `MANAGE_EXTERNAL_STORAGE` 或整条 MediaStore 落盘层）；收件链路
 * 只认真实路径（清单、分块读字节、续传），改不动也不该为此改。复制一份是这里唯一干净的做法。
 *
 * **落点与重名**：落点是固定子目录（`Pictures|Movies|Music|Download` 下的 `OrbDrop/`），
 * 重名先问媒体库里有没有（同 `DISPLAY_NAME` + `RELATIVE_PATH`），有就按 `名字 (1).ext` 往后排
 * —— 与桌面端落盘的 S-01 口径一致，用户看到的是两份不同的文件，而不是一条被覆盖的消息。
 *
 * **实况照片**（`live = true`，由 Rust 侧按设备 profile 转换成 Motion Photo 容器后再交来）：
 * MIME 固定 `image/jpeg`；重名编号插在 `_MP` 前（`foo (1)_MP.jpg`），保持相册的命名识别；
 * 写完 `IS_PENDING=0` 后可读回 MediaStore `XMP` 列核对索引（只读，不伪造，不影响返回值）。
 * 老系统（< Android 10）走 SAF 原流程，不经过转换。
 */
@InvokeArg
class ExportArgs {
  lateinit var path: String
  /**
   * 界面上的显示名（收件项的文件名 / 会话里那张图的名字）。
   *
   * 会话图片的路径是 `chat-vault/blobs/<消息 id>.bin`（封装格式，Rust 侧已经解成一份原始图片的
   * 临时文件），**名字必须由界面给**：拿路径的文件名会得到 `<id>.bin` —— 相册里一个打不开的
   * 二进制文件，这正是真机反馈的那个 bug。缺省时退回文件自己的名字。
   */
  var name: String? = null
  /**
   * 这份文件是不是 Rust 侧转换成 Motion Photo 容器的实况照片（缺省 false，向后兼容旧调用）。
   */
  var live: Boolean? = false
}

@TauriPlugin
class ExportFilePlugin(private val activity: Activity) : Plugin(activity) {

  /**
   * 只读设备 profile（后端 `live_convert::DeviceProfile`）：厂商/品牌/型号、API 级别、
   * ROM 属性（best-effort 反射 `android.os.SystemProperties`，读不到给空串）与相册包版本号。
   * Rust 侧据此判断这台设备在不在实况照片安全自动转换范围；查询失败由 Rust 按原文件保存。
   */
  @Command
  fun deviceProfile(invoke: Invoke) {
    try {
      val out = JSObject()
      out.put("manufacturer", Build.MANUFACTURER ?: "")
      out.put("brand", Build.BRAND ?: "")
      out.put("model", Build.MODEL ?: "")
      out.put("sdkInt", Build.VERSION.SDK_INT)
      out.put("release", Build.VERSION.RELEASE ?: "")
      out.put("display", Build.DISPLAY ?: "")
      val props = JSObject()
      props.put("miuiUiVersionCode", systemProperty("ro.miui.ui.version.code"))
      props.put("oplusRom", systemProperty("ro.build.version.oplusrom"))
      props.put("emui", systemProperty("ro.build.version.emui"))
      props.put("magic", systemProperty("ro.build.version.magic"))
      props.put("vivoOs", systemProperty("ro.vivo.os.version"))
      out.put("props", props)
      val galleries = JSObject()
      for (pkg in GALLERY_PACKAGES) {
        galleryVersionCode(pkg)?.let { galleries.put(pkg, it) }
      }
      out.put("galleries", galleries)
      invoke.resolve(out)
    } catch (e: Exception) {
      invoke.reject(e.message ?: e.toString())
    }
  }

  /** `android.os.SystemProperties.get(key, "")` 的反射调用；隐藏 API 被拦或 ROM 没这个属性时返回空串。 */
  private fun systemProperty(key: String): String {
    return try {
      val cls = Class.forName("android.os.SystemProperties")
      val get = cls.getMethod("get", String::class.java, String::class.java)
      (get.invoke(null, key, "") as? String)?.trim().orEmpty()
    } catch (_: Throwable) {
      ""
    }
  }

  /** 只读查询相册包的 `longVersionCode`；未安装 / 包不可见 / 查询失败返回 null。 */
  private fun galleryVersionCode(pkg: String): Long? {
    return try {
      val pm = activity.packageManager
      val info: PackageInfo = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        pm.getPackageInfo(pkg, PackageManager.PackageInfoFlags.of(0))
      } else {
        @Suppress("DEPRECATION")
        pm.getPackageInfo(pkg, 0)
      }
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
        info.longVersionCode
      } else {
        @Suppress("DEPRECATION")
        info.versionCode.toLong()
      }
    } catch (_: Exception) {
      null
    }
  }

  /** 结构化保存失败：`code` 由 Rust 侧解析（`NOT_PUBLISHED` / `UNKNOWN_STATE`）。 */
  private class PublishException(val code: String, message: String) : Exception(message)

  /** 插入 MediaStore 前算好的参数（准备阶段失败确定未发布）。 */
  private class SavePlan(
    val mime: String,
    val collection: Uri,
    val relative: String,
    val place: String,
    val values: ContentValues,
  )

  @Command
  fun saveToPublic(invoke: Invoke) {
    val args = try {
      invoke.parseArgs(ExportArgs::class.java)
    } catch (e: Exception) {
      invoke.reject(e.message ?: e.toString(), ERROR_NOT_PUBLISHED)
      return
    }
    val file = try {
      val owned = AppFiles.requireOwned(activity, args.path, R.string.export_not_owned)
      if (!owned.exists()) throw IllegalArgumentException(activity.getString(R.string.export_missing, args.path))
      if (owned.isDirectory) throw IllegalArgumentException(activity.getString(R.string.export_is_directory))
      owned
    } catch (e: Exception) {
      invoke.reject(e.message ?: e.toString(), ERROR_NOT_PUBLISHED)
      return
    }
    val display = displayName(args.name, file)
    val live = args.live == true
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
      // 一个 1 GB 的视频不该占着 UI 线程（同 `PickFilePlugin.picked` 的取舍）。
      Thread {
        try {
          val out = saveToMediaStore(file, display, live)
          activity.runOnUiThread { invoke.resolve(out) }
        } catch (e: PublishException) {
          activity.runOnUiThread { invoke.reject(e.message ?: e.toString(), e.code) }
        } catch (e: Exception) {
          // 未分类异常（可能在 IS_PENDING=0 发布之后）：保守报状态未知，Rust 不会重试原件。
          activity.runOnUiThread { invoke.reject(e.message ?: e.toString(), ERROR_UNKNOWN_STATE) }
        }
      }.start()
      return
    }
    // 老系统：交给系统「保存到」对话框（SAF）。打不开就是真的没有可用的文件管理器。
    try {
      startActivityForResult(invoke, createDocumentIntent(display, mimeOf(display, file)), "created")
    } catch (e: Exception) {
      invoke.reject(e.message ?: activity.getString(R.string.export_open_failed))
    }
  }

  /** 老系统那条 SAF 路的结果：`RESULT_OK` = 用户挑好了落点，取消 = `{saved:false}`。 */
  @ActivityCallback
  fun created(invoke: Invoke, result: ActivityResult) {
    val target = result.data?.data
    if (result.resultCode != Activity.RESULT_OK || target == null) {
      resolveSaved(invoke, false, "chosen")
      return
    }
    // 源路径从这次调用的原始参数里再读一次（`Invoke` 一直带着 argsJson，见 `Invoke.getArgs`）。
    val source = try {
      AppFiles.requireOwned(
        activity,
        invoke.parseArgs(ExportArgs::class.java).path,
        R.string.export_not_owned,
      )
    } catch (e: Exception) {
      invoke.reject(e.message ?: e.toString())
      return
    }
    Thread {
      try {
        copyInto(target, source)
        activity.runOnUiThread { resolveSaved(invoke, true, "chosen") }
      } catch (e: Exception) {
        activity.runOnUiThread { invoke.reject(e.message ?: e.toString()) }
      }
    }.start()
  }

  /**
   * Android 10+ 直写媒体库。返回前把 `IS_PENDING` 清掉 —— 不清的话这一条对相册/选择器
   * **永远不可见**，用户只会看到一句"已保存"却哪儿都找不到。
   */
  @RequiresApi(Build.VERSION_CODES.Q)
  private fun saveToMediaStore(file: File, display: String, live: Boolean): JSObject {
    val resolver = activity.contentResolver
    // 插入之前的准备（MIME/重名查询/ContentValues/EXIF）：还没有任何媒体库条目，确定未发布。
    val plan = try {
      // 转换后的实况照片是标准 JPEG 容器（主图 JPEG + 追加 MP4）：MIME 固定 image/jpeg 进相册。
      val mime = if (live) "image/jpeg" else mimeOf(display, file)
      val collection: Uri
      val dir: String
      val place: String
      when {
        mime.startsWith("image/") -> {
          collection = MediaStore.Images.Media.EXTERNAL_CONTENT_URI
          dir = Environment.DIRECTORY_PICTURES
          place = "gallery"
        }
        mime.startsWith("video/") -> {
          collection = MediaStore.Video.Media.EXTERNAL_CONTENT_URI
          dir = Environment.DIRECTORY_MOVIES
          place = "gallery"
        }
        mime.startsWith("audio/") -> {
          collection = MediaStore.Audio.Media.EXTERNAL_CONTENT_URI
          dir = Environment.DIRECTORY_MUSIC
          place = "music"
        }
        else -> {
          collection = MediaStore.Downloads.EXTERNAL_CONTENT_URI
          dir = Environment.DIRECTORY_DOWNLOADS
          place = "downloads"
        }
      }
      // 末尾的斜杠是 `RELATIVE_PATH` 的规范形状（媒体库自己写回来的也是这样），重名查询要用它。
      val relative = "$dir/OrbDrop/"
      val values = ContentValues().apply {
        put(MediaStore.MediaColumns.DISPLAY_NAME, uniqueName(collection, relative, display, live))
        put(MediaStore.MediaColumns.MIME_TYPE, mime)
        put(MediaStore.MediaColumns.RELATIVE_PATH, relative)
        put(MediaStore.MediaColumns.IS_PENDING, 1)
        // 相册时间线靠这一列：部分 ROM 不会自己从 EXIF 抽拍摄时间。读不到就不写，保存照常。
        // 列自 API 29 起在 MediaColumns（旧的 Images.ImageColumns.DATE_TAKEN 在 29 已移除），单位毫秒。
        if (mime.startsWith("image/")) {
          exifTakenAt(file)?.let { put(MediaStore.MediaColumns.DATE_TAKEN, it) }
        }
      }
      SavePlan(mime, collection, relative, place, values)
    } catch (e: Exception) {
      throw PublishException(ERROR_NOT_PUBLISHED, e.message ?: e.toString())
    }
    val uri = try {
      resolver.insert(plan.collection, plan.values)
    } catch (e: Exception) {
      // insert 抛异常（Binder/Provider 中途失败）无法确认行是否已建：按状态未知处理。
      throw PublishException(ERROR_UNKNOWN_STATE, e.message ?: e.toString())
    } ?: throw PublishException(ERROR_NOT_PUBLISHED, activity.getString(R.string.export_no_output))
    try {
      copyInto(uri, file)
      val publish = ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }
      val updated = resolver.update(uri, publish, null, null)
      if (updated != 1) {
        throw IllegalStateException(activity.getString(R.string.export_publish_failed))
      }
    } catch (e: Exception) {
      // 失败（含 update 返回 0：IS_PENDING 没解除）就删掉那条占位记录：
      // 删除成功（确实没有已发布条目）→ NOT_PUBLISHED，允许 Rust 回退原文件一次；
      // 删除失败/返回 0（占位可能还在）→ UNKNOWN_STATE，绝不自动重试避免重复保存。
      val deleted = try {
        resolver.delete(uri, null, null) > 0
      } catch (_: Exception) {
        false
      }
      val reason = e.message ?: e.toString()
      if (deleted) {
        throw PublishException(ERROR_NOT_PUBLISHED, reason)
      }
      throw PublishException(
        ERROR_UNKNOWN_STATE,
        activity.getString(R.string.export_unknown_state, reason),
      )
    }
    // 实况照片：IS_PENDING=0 之后读回 MediaStore `XMP` 列（只读索引，由 MediaProvider 解析文件
    // XMP 得到），记日志核对小米相册等依赖的索引是否已就绪；不影响 `{saved, place}` 返回值。
    if (live && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      checkXmpIndexed(uri)
    }
    return savedObject(true, plan.place)
  }

  /**
   * 核对保存后的 MediaStore `XMP` 索引列（API 30+ 的只读列；常量为 `MediaStore.MediaColumns.XMP`，
   * 经 `Images.Media` 继承可用）。为空多半是 MediaProvider 还在异步解析或 ROM 未解析 —— 只记
   * 日志，不伪造写入；也不额外调 `MediaScannerConnection.scanFile`（这里只有 content URI，
   * 重新扫描在部分 ROM 可能产生重复条目），留给真机验收确认。
   */
  @RequiresApi(Build.VERSION_CODES.R)
  private fun checkXmpIndexed(uri: Uri) {
    try {
      val column = MediaStore.MediaColumns.XMP
      val cursor = activity.contentResolver.query(uri, arrayOf(column), null, null, null)
      if (cursor == null) {
        Log.w(TAG, "实况保存后查询 MediaStore XMP 列返回空游标：$uri")
        return
      }
      cursor.use { c ->
        if (!c.moveToFirst()) {
          Log.w(TAG, "实况保存后未查到 MediaStore 记录，跳过 XMP 索引检查：$uri")
          return
        }
        val index = c.getColumnIndex(column)
        var indexed = false
        if (index >= 0) {
          indexed = when (c.getType(index)) {
            Cursor.FIELD_TYPE_NULL -> false
            Cursor.FIELD_TYPE_BLOB -> {
              val blob = c.getBlob(index)
              blob != null && blob.isNotEmpty()
            }
            else -> !c.getString(index).isNullOrEmpty()
          }
        }
        if (indexed) {
          Log.i(TAG, "实况照片 MediaStore XMP 列已索引：$uri")
        } else {
          Log.w(TAG, "实况照片 MediaStore XMP 列为空（可能仍在异步索引或 ROM 未解析）：$uri")
        }
      }
    } catch (e: Exception) {
      Log.w(TAG, "读取 MediaStore XMP 索引列失败（忽略，不影响保存）：${e.message}")
    }
  }

  /**
   * 从图片 EXIF 里取拍摄时间（epoch 毫秒）。读不到、解析失败或格式不支持（如老系统上的 HEIC）
   * 都返回 null —— 调用方不写 DATE_TAKEN，不影响保存本身。
   */
  @RequiresApi(Build.VERSION_CODES.Q)
  private fun exifTakenAt(file: File): Long? {
    return try {
      val exif = ExifInterface(file)
      val original = exif.getAttribute(ExifInterface.TAG_DATETIME_ORIGINAL)?.takeIf { it.isNotBlank() }
      val fallback = exif.getAttribute(ExifInterface.TAG_DATETIME)?.takeIf { it.isNotBlank() }
      if (original == null && fallback == null) return null
      // OffsetTimeOriginal / OffsetTime 的平台常量从 API 30 才有；按列名读，API 29 取不到就是
      // null（退回设备本地时区），也不会因为字段不存在而崩。
      // 两者各自用各自的时区偏移；DateTimeOriginal 非空但格式非法时继续尝试 DateTime，
      // 都解析失败才跳过 DATE_TAKEN。
      if (original != null) {
        parseExifDateTime(original, exif.getAttribute(TAG_OFFSET_TIME_ORIGINAL))?.let { return it }
      }
      if (fallback != null) {
        parseExifDateTime(fallback, exif.getAttribute(TAG_OFFSET_TIME))?.let { return it }
      }
      Log.w(TAG, "EXIF 拍摄时间解析失败，跳过 DATE_TAKEN：${file.name}")
      null
    } catch (e: Exception) {
      Log.w(TAG, "读取图片 EXIF 拍摄时间失败，跳过 DATE_TAKEN：${file.name}（${e.message}）")
      null
    }
  }

  /** EXIF 时间串 `yyyy:MM:dd HH:mm:ss` 按偏移（缺省按设备本地时区）换算成 epoch 毫秒。 */
  private fun parseExifDateTime(raw: String, offset: String?): Long? {
    val text = raw.trim()
    val format = SimpleDateFormat(EXIF_DATETIME_PATTERN, Locale.US)
    format.isLenient = false
    format.timeZone = parseExifOffset(offset) ?: TimeZone.getDefault()
    val pos = ParsePosition(0)
    val date = format.parse(text, pos)
    if (date == null || pos.index != text.length) {
      return null
    }
    return date.time
  }

  /** `+08:00` / `-05:30`（也认 `+0800`、`Z`）→ 固定偏移时区；形状不对返回 null。 */
  private fun parseExifOffset(offset: String?): TimeZone? {
    val text = offset?.trim()?.takeIf { it.isNotEmpty() } ?: return null
    if (text.equals("Z", ignoreCase = true)) return TimeZone.getTimeZone("UTC")
    val match = EXIF_OFFSET_PATTERN.matchEntire(text) ?: return null
    val hours = match.groupValues[2].toInt()
    val minutes = match.groupValues[3].toInt()
    if (minutes > 59) return null
    val sign = if (match.groupValues[1] == "-") -1 else 1
    val millis = sign * (hours * 60 + minutes) * 60 * 1000
    // SimpleTimeZone 的合法范围：-12:00 .. +14:00。
    if (millis < -12 * 60 * 60 * 1000 || millis > 14 * 60 * 60 * 1000) return null
    return SimpleTimeZone(millis, "EXIF$text")
  }

  /** 把源文件的字节写进已经拿到的目标 URI（两条路共用）。 */
  private fun copyInto(target: Uri, source: File) {
    val out = activity.contentResolver.openOutputStream(target)
      ?: throw IllegalStateException(activity.getString(R.string.export_no_output))
    out.use { sink ->
      source.inputStream().use { it.copyTo(sink) }
    }
  }

  /**
   * 同一目录下不重名的显示名：`名字.ext` → `名字 (1).ext` → …（最多问 999 次，之后带时间戳，
   * 免得在一个几千项的相册里排到天荒地老）。
   *
   * 实况照片（`live = true`）的 Motion Photo 文件名约定以 `_MP` 结尾（`foo_MP.jpg`）：重名
   * 编号必须插在 `_MP` 前 → `foo (1)_MP.jpg`；普通文件仍然是 `名字 (1).ext`。
   */
  @RequiresApi(Build.VERSION_CODES.Q)
  private fun uniqueName(collection: Uri, relative: String, name: String, live: Boolean): String {
    val dot = name.lastIndexOf('.')
    val stem = if (dot > 0) name.substring(0, dot) else name
    val ext = if (dot > 0) name.substring(dot) else ""
    val mpSuffix = if (live) {
      when {
        stem.endsWith("_MP") -> "_MP"
        stem.endsWith("MP") -> "MP"
        else -> ""
      }
    } else {
      ""
    }
    val base = if (mpSuffix.isNotEmpty()) stem.dropLast(mpSuffix.length) else stem
    var n = 0
    while (n < 999) {
      val candidate = if (n == 0) name else "$base ($n)$mpSuffix$ext"
      if (!exists(collection, relative, candidate)) return candidate
      n += 1
    }
    return "$base (${System.currentTimeMillis()})$mpSuffix$ext"
  }

  /** 媒体库里同目录、同名的那一项在不在（`RELATIVE_PATH` 是 API 29 才有的列）。 */
  @RequiresApi(Build.VERSION_CODES.Q)
  private fun exists(collection: Uri, relative: String, name: String): Boolean {
    val selection =
      "${MediaStore.MediaColumns.DISPLAY_NAME} = ? AND ${MediaStore.MediaColumns.RELATIVE_PATH} = ?"
    val args = arrayOf(name, relative)
    activity.contentResolver
      .query(collection, arrayOf(MediaStore.MediaColumns._ID), selection, args, null)
      ?.use { cursor -> return cursor.moveToFirst() }
    return false
  }

  /** 老系统那条：系统的「保存到」对话框，带一个像样的默认名字与 MIME。 */
  private fun createDocumentIntent(display: String, mime: String): Intent =
    Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
      addCategory(Intent.CATEGORY_OPENABLE)
      type = mime
      putExtra(Intent.EXTRA_TITLE, display)
    }

  /**
   * 共享存储里该用的名字：界面给的显示名优先，缺省退回文件自己的名字。
   *
   * **只留最后一段**：显示名可能来自对端（会话图片的显示名就是一条消息里的字符串），带
   * `/` 或 `\` 时不能让它变成子目录。Rust 那一侧对封装内容已经净化过一次，这里是第二道。
   */
  private fun displayName(requested: String?, file: File): String {
    val raw = requested?.trim()?.takeIf { it.isNotEmpty() } ?: file.name
    val leaf = raw.substringAfterLast('/').substringAfterLast('\\').trim()
    return leaf.ifEmpty { file.name }
  }

  /**
   * 按**显示名**的扩展名问系统要 MIME（问不到再退回源文件的扩展名，最后是通用的二进制
   * 类型）。名字优先：会话图片的源文件是解封装出来的临时文件，名字才是对用户有意义的那份；
   * 而且媒体库按 MIME 决定进相册还是下载。
   *
   * `apk` 先钉死：系统那张表里不一定有它，而这是一个会出现在收件里的常见类型。
   */
  private fun mimeOf(name: String, file: File): String {
    val ext = name.substringAfterLast('.', "").lowercase()
    if (ext == "apk") return "application/vnd.android.package-archive"
    MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext)?.let { return it }
    val fileExt = file.extension.lowercase()
    if (fileExt == "apk") return "application/vnd.android.package-archive"
    return MimeTypeMap.getSingleton().getMimeTypeFromExtension(fileExt)
      ?: "application/octet-stream"
  }

  private fun resolveSaved(invoke: Invoke, saved: Boolean, place: String) {
    invoke.resolve(savedObject(saved, place))
  }

  private fun savedObject(saved: Boolean, place: String): JSObject = JSObject().apply {
    put("saved", saved)
    put("place", place)
  }

  private companion object {
    private const val TAG = "orbdrop-export"
    /** 与 Rust `export::ERR_CODE_NOT_PUBLISHED` / `ERR_CODE_UNKNOWN_STATE` 对齐。 */
    private const val ERROR_NOT_PUBLISHED = "NOT_PUBLISHED"
    private const val ERROR_UNKNOWN_STATE = "UNKNOWN_STATE"
    private const val EXIF_DATETIME_PATTERN = "yyyy:MM:dd HH:mm:ss"
    /** 需要查询版本的相册包（与 Rust 侧 `live_convert` 的 profile 判据对应）。 */
    private val GALLERY_PACKAGES = listOf(
      "com.miui.gallery",
      "com.coloros.gallery3d",
      "com.vivo.gallery",
      "com.hihonor.photos",
      "com.sec.android.gallery3d",
      "com.google.android.apps.photos",
    )
    // 平台 ExifInterface 的同名常量从 API 30 起才存在，这里直接写列名。
    private const val TAG_OFFSET_TIME_ORIGINAL = "OffsetTimeOriginal"
    private const val TAG_OFFSET_TIME = "OffsetTime"
    private val EXIF_OFFSET_PATTERN = Regex("([+-])(\\d{2}):?(\\d{2})")
  }
}