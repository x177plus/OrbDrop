package com.x177plus.orbdrop

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.net.Uri
import android.util.Base64
import androidx.core.content.FileProvider
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.UUID

/**
 * 系统剪贴板（后端 `clipboard::copy_text` 与剪贴板同步）。
 *
 * Android WebView 的 `navigator.clipboard` 永远拒绝写入；而剪贴板同步需要读/写当前
 * 文本或图片，也必须落到原生。Android 10+ 对**读**剪贴板有限制（只有前台应用能读全文），
 * 后台服务里读不到时返回空 —— 这是系统行为，不是错误。
 *
 * 同步写入的 label 带 `OrbDropSync:` 前缀，读取时通过 `self` 回传；Rust 另外还有
 * 内容哈希去重（和系统里其它剪贴板工具共存时防止回环）。
 */
@InvokeArg
class CopyTextArgs {
  lateinit var text: String
}

@InvokeArg
class WriteSyncArgs {
  lateinit var kind: String
  var text: String? = null
  var mime: String? = null
  var dataBase64: String? = null
}

@TauriPlugin
class ClipboardPlugin(private val activity: Activity) : Plugin(activity) {

  @Command
  fun writeText(invoke: Invoke) {
    val args = invoke.parseArgs(CopyTextArgs::class.java)
    val clipboard = activity.getSystemService(ClipboardManager::class.java)
    if (clipboard == null) {
      invoke.reject(activity.getString(R.string.clipboard_unavailable))
      return
    }
    try {
      clipboard.setPrimaryClip(ClipData.newPlainText(activity.getString(R.string.app_name), args.text))
      invoke.resolve()
    } catch (e: Exception) {
      invoke.reject(e.message ?: e.toString())
    }
  }

  @Command
  fun readSync(invoke: Invoke) {
    try {
      val clipboard = activity.getSystemService(ClipboardManager::class.java)
      val clip = clipboard?.primaryClip
      if (clip == null || clip.itemCount == 0) {
        invoke.resolve(JSObject())
        return
      }
      val label = clip.description.label?.toString() ?: ""
      val self = label.startsWith(SYNC_LABEL_PREFIX)
      val out = JSObject()
      out.put("self", self)
      // 图片优先：图片剪贴板通常也会带一个描述性的 uri/text。
      for (i in 0 until clip.itemCount) {
        val item = clip.getItemAt(i)
        val uri = item.uri ?: continue
        val mime = activity.contentResolver.getType(uri) ?: continue
        if (!mime.lowercase().startsWith("image/")) continue
        val bytes = readBytes(uri, MAX_RAW_IMAGE_BYTES)
        if (bytes == null || bytes.isEmpty()) continue
        out.put("kind", "image")
        out.put("mime", mime)
        out.put("dataBase64", Base64.encodeToString(bytes, Base64.NO_WRAP))
        invoke.resolve(out)
        return
      }
      for (i in 0 until clip.itemCount) {
        val item = clip.getItemAt(i)
        val text = item.text?.toString() ?: item.coerceToText(activity)?.toString()
        if (!text.isNullOrEmpty()) {
          out.put("kind", "text")
          out.put("text", text)
          invoke.resolve(out)
          return
        }
      }
      invoke.resolve(JSObject())
    } catch (e: Exception) {
      invoke.reject(e.message ?: e.toString())
    }
  }

  @Command
  fun writeSync(invoke: Invoke) {
    val args = invoke.parseArgs(WriteSyncArgs::class.java)
    val clipboard = activity.getSystemService(ClipboardManager::class.java)
    if (clipboard == null) {
      invoke.reject(activity.getString(R.string.clipboard_unavailable))
      return
    }
    try {
      val label = SYNC_LABEL_PREFIX + UUID.randomUUID().toString()
      when (args.kind) {
        "text" -> clipboard.setPrimaryClip(ClipData.newPlainText(label, args.text ?: ""))
        "image" -> {
          val mime = (args.mime ?: "image/png").lowercase()
          val bytes = Base64.decode(args.dataBase64 ?: "", Base64.DEFAULT)
          if (bytes.isEmpty()) throw IllegalArgumentException(activity.getString(R.string.paste_empty))
          val ext = when (mime) {
            "image/jpeg", "image/jpg" -> "jpg"
            "image/webp" -> "webp"
            "image/gif" -> "gif"
            else -> "png"
          }
          val dir = File(activity.cacheDir, "clipboard-sync")
          if (!dir.exists() && !dir.mkdirs()) {
            throw IllegalStateException("无法创建剪贴板缓存目录")
          }
          // 清掉旧的一份，只留当前（不存历史）。
          dir.listFiles()?.forEach { it.delete() }
          val file = File(dir, "sync-" + UUID.randomUUID().toString().take(8) + "." + ext)
          file.writeBytes(bytes)
          val uri = FileProvider.getUriForFile(activity, activity.packageName + ".fileprovider", file)
          clipboard.setPrimaryClip(ClipData.newUri(activity.contentResolver, label, uri))
        }
        else -> throw IllegalArgumentException("不支持的剪贴板内容类型")
      }
      invoke.resolve()
    } catch (e: Exception) {
      invoke.reject(e.message ?: e.toString())
    }
  }

  private fun readBytes(uri: Uri, limit: Int): ByteArray? {
    val input = activity.contentResolver.openInputStream(uri) ?: return null
    input.use { ins ->
      val out = ByteArrayOutputStream()
      val buf = ByteArray(64 * 1024)
      var total = 0
      while (true) {
        val n = ins.read(buf)
        if (n <= 0) break
        total += n
        if (total > limit) return null
        out.write(buf, 0, n)
      }
      return out.toByteArray()
    }
  }

  companion object {
    private const val SYNC_LABEL_PREFIX = "OrbDropSync:"
    private const val MAX_RAW_IMAGE_BYTES = 16 * 1024 * 1024
  }
}
