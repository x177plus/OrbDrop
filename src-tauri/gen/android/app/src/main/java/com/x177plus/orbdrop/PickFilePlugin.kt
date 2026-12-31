package com.x177plus.orbdrop

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.DocumentsContract
import android.provider.MediaStore
import androidx.activity.result.ActivityResult
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.util.ArrayDeque
import java.util.HashSet

/**
 * 会话里那颗「＋」在安卓上的落点（后端 `mobile::pick_files` 那条命令）。
 *
 * **为什么要有它**：桌面端那颗「＋」开的是自绘的本机文件浏览器（`FilePicker.svelte` + `fs_browse`
 * 那几条命令），安卓上这套走不通 —— 没有盘符，分区存储也不给"按路径列共享存储"（非媒体文件
 * 连读都读不到，只能走 SAF 的 URI 读授权）。所以这里换成**系统选择器**：图片走照片选择器
 * （Android 13 起；老系统退回 `ACTION_GET_CONTENT`），文件走 `ACTION_GET_CONTENT`。两者都
 * **不需要任何存储权限** —— 系统把选中那几个 URI 的读授权随结果一起给我们。
 *
 * **为什么回来还得拷一份**：`content://` 那串 URI 在 WebView 的 JS 里读不出字节（它属于
 * ContentResolver），而发文件走的是推送、发图片走的是会话消息，两条都只认本机**真实路径**
 * （清单要按路径列、对端要按路径分块取字节，见 `transfer`）。所以这一跳与剪贴板那条
 * （`PasteImagePlugin`）是同一件事：把 URI 后面的字节拷成一份暂存文件、把**路径**交回界面。
 * 落点 `cacheDir/pick/`：应用私有缓存（系统空间紧张时可回收），而且**不在**自家数据目录
 * （`/data/user/0/<包名>/OrbDrop`）那棵子树里 —— 那棵子树会被 `unsafe` 判成"本机凭据"、
 * 当场拒掉推送（见 `unsafe::is_own_data_path` 与 `paste.rs` 的同一段说明）。
 *
 * 取消 = 空列表（**不是**错误）：用户按返回键退出选择器是正常操作，界面那边什么都不该发生。
 *
 * 每一句会端到界面上的话（`invoke.reject` 的字符串）都按"给人看"写：它会在移动端变成一条 toast。
 */
@InvokeArg
class PickArgs {
  /** `"image"`、`"file"` 或 `"folder"`（后端只放这三个值过来；别的按文件处理）。 */
  var kind: String? = null
}

@TauriPlugin(
  permissions = [
    Permission(
      strings = [
        Manifest.permission.READ_MEDIA_IMAGES,
        Manifest.permission.READ_MEDIA_VIDEO,
      ],
      alias = PAIRED_VIDEO_PERMISSION_ALIAS,
    ),
    Permission(
      strings = [Manifest.permission.READ_EXTERNAL_STORAGE],
      alias = PAIRED_VIDEO_PERMISSION_ALIAS_LEGACY,
    ),
  ]
)
class PickFilePlugin(private val activity: Activity) : Plugin(activity) {

  /** 权限申请期间挂起的选图结果：允许后对同一批 vivo JPG 重试拷贝配对 MP4。 */
  private class PendingPairedPick(val invoke: Invoke, val result: JSObject, val pairs: List<Pair<Uri, File>>)

  private var pendingPairedPick: PendingPairedPick? = null

  /** 已由插件自己了结的 invoke id：迟到/重复的权限回调按它跳过，避免重复回包。 */
  private var settledPickInvokeId: Long = -1L

  /** 以「先来后到」resolve 旧的挂起结果（若存在），保证旧 invoke 不会被遗弃。 */
  private fun settlePendingPairedPick() {
    val old = pendingPairedPick ?: return
    pendingPairedPick = null
    settledPickInvokeId = old.invoke.id
    old.invoke.resolve(old.result)
  }

  @Command
  fun pick(invoke: Invoke) {
    val args = invoke.parseArgs(PickArgs::class.java)
    val kind = args.kind
    val intent = when (kind) {
      "image" -> imageIntent()
      // 目录只能一次选一棵（系统没有"多目录树"这回事），所以单独一支。
      "folder" -> treeIntent()
      else -> fileIntent()
    }
    if (kind != "folder") intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
    try {
      startActivityForResult(invoke, intent, "picked")
    } catch (e: Exception) {
      invoke.reject(e.message ?: activity.getString(R.string.pick_open_failed))
    }
  }

  /** 选择器回来了（`RESULT_OK` = 选了几项，取消 = `RESULT_CANCELED`）。 */
  @ActivityCallback
  fun picked(invoke: Invoke, result: ActivityResult) {
    if (result.resultCode != Activity.RESULT_OK) {
      // 取消：回一份空表。界面据此直接返回，不提示、不报错。
      settlePendingPairedPick()
      val empty = JSObject()
      empty.put("files", JSArray())
      invoke.resolve(empty)
      return
    }
    // `@ActivityCallback` 在主线程上执行；这里可能是一整个 500 MB–1 GB 的视频/安装包
    // （或一整棵目录），`copyToCache` 的 `ins.copyTo` 不能占着 UI 线程（否则就是 ANR）。
    // URI 先在主线程取好：目录树那一支拿的是 `data.data` 本身（它才是 tree URI），
    // 普通文件那一支拿 `clipData` / `data`；两种解析都在后台线程里完成。
    val tree = result.data?.data?.takeIf { DocumentsContract.isTreeUri(it) }
    val data = result.data
    Thread {
      try {
        val files = JSArray()
        val pairedJpgs = ArrayList<Pair<Uri, File>>()
        if (tree != null) {
          files.put(copyTreeToCache(tree))
        } else {
          for (uri in urisOf(data)) {
            val obj = UriStaging.copyToCache(activity, uri)
            files.put(obj)
            val staged = File(obj.getString("path"))
            if (UriStaging.isVivoPairedJpg(staged)) pairedJpgs.add(uri to staged)
          }
        }
        val out = JSObject()
        out.put("files", files)
        // vivo 双文件实况：选中 JPG 带配对尾但尚无媒体读权限时，按需申请一次权限
        // （拒绝也照常 resolve 原结果；允许后重拷配对 MP4 的拷贝再 resolve）。
        val needsPermission =
          pairedJpgs.isNotEmpty() &&
            pairedJpgs.any { UriStaging.needsPairedVideoPermission(activity, it.second) }
        activity.runOnUiThread {
          if (needsPermission) {
            val alias = pairedVideoPermissionAlias()
            val old = pendingPairedPick
            pendingPairedPick = PendingPairedPick(invoke, out, pairedJpgs)
            // 同一插件重入：先了结旧的挂起结果（Tauri 的权限回调槽位只保留最后一次请求，
            // 旧 invoke 不在这里 resolve 就永远收不到回调）。
            if (old != null) {
              settledPickInvokeId = old.invoke.id
              old.invoke.resolve(old.result)
            }
            try {
              requestPermissionForAlias(alias, invoke, "pairedVideoPermission")
            } catch (_: Exception) {
              if (pendingPairedPick?.invoke?.id == invoke.id) {
                pendingPairedPick = null
                invoke.resolve(out)
              }
            }
          } else {
            settlePendingPairedPick()
            invoke.resolve(out)
          }
        }
      } catch (e: Exception) {
        activity.runOnUiThread {
          settlePendingPairedPick()
          invoke.reject(e.message ?: e.toString())
        }
      }
    }.start()
  }

  /**
   * 媒体读权限申请回调：无论允许还是拒绝都继续 resolve 原选图结果。
   * 允许时在后台线程对这批 vivo JPG 重试 `copyPairedVivoVideo`（查询/拷贝可能较大），完成后回主线程。
   */
  @PermissionCallback
  fun pairedVideoPermission(invoke: Invoke) {
    if (invoke.id == settledPickInvokeId) return
    val pending = pendingPairedPick
    if (pending == null || pending.invoke.id != invoke.id) {
      settledPickInvokeId = invoke.id
      invoke.reject(STALE_PENDING_MESSAGE)
      return
    }
    pendingPairedPick = null
    settledPickInvokeId = invoke.id
    val canQuery = UriStaging.canQueryPairedVideos(activity)
    if (!canQuery) {
      invoke.resolve(pending.result)
      return
    }
    Thread {
      try {
        for ((uri, jpg) in pending.pairs) {
          UriStaging.copyPairedVivoVideo(activity, uri, jpg)
        }
      } catch (_: Exception) {
        // 配对是尽力而为：不因失败挡住选图结果
      }
      activity.runOnUiThread { invoke.resolve(pending.result) }
    }.start()
  }

  /**
   * 选图片的那一支：**先请系统的照片选择器**（Android 13 起，`ACTION_PICK_IMAGES`）——
   * 它只列媒体库里的图与视频、响应快，而且同样免权限；这台机器上没有它（老系统，
   * `resolveActivity` 返回 null）就退回 `ACTION_GET_CONTENT`，那一条在任何一个安卓 ROM 上
   * 都有人接手（通常就是"文件"应用，也能选到图片）。
   */
  private fun imageIntent(): Intent {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
      val picker = Intent(MediaStore.ACTION_PICK_IMAGES)
      picker.type = "image/*"
      if (picker.resolveActivity(activity.packageManager) != null) return picker
    }
    return openable("image/*")
  }

  /** 选文件的那一支：任何类型都列出来（通配符见 `ANY_TYPE`；用户要发什么由他挑，不按扩展名收窄）。 */
  private fun fileIntent(): Intent = openable(ANY_TYPE)

  /**
   * 选目录的那一支：系统的目录选择器（SAF，`ACTION_OPEN_DOCUMENT_TREE`）。
   *
   * **为什么不是 `ACTION_GET_CONTENT`**：那条路给的是"一个文件"，目录根本不作为一个可选项
   * 出现；`ACTION_OPEN_DOCUMENT_TREE` 是系统给"把一整棵目录的读权限交出去"的唯一入口。
   * 同样不要任何存储权限 —— 返回的 tree URI 自带对整棵树的读授权（含之后新建的子项）。
   * 它**只支持一次一棵**（没有多选）：手机上一次选两个目录只能分两次发。
   */
  private fun treeIntent(): Intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)

  private fun openable(type: String): Intent {
    val intent = Intent(Intent.ACTION_GET_CONTENT)
    intent.addCategory(Intent.CATEGORY_OPENABLE)
    intent.type = type
    return intent
  }

  /** 结果里的 URI：多选在 `clipData` 里，单选在 `data` 里（两者都可能有，一个都没选就是空的）。 */
  private fun urisOf(data: Intent?): List<Uri> {
    if (data == null) return emptyList()
    val out = mutableListOf<Uri>()
    val clip = data.clipData
    if (clip != null) {
      for (i in 0 until clip.itemCount) {
        clip.getItemAt(i)?.uri?.let { out.add(it) }
      }
    } else {
      data.data?.let { out.add(it) }
    }
    return out
  }

  /**
   * 一棵目录树（`ACTION_OPEN_DOCUMENT_TREE` 交回的 tree URI）→ 缓存里的一整棵目录。
   *
   * **为什么必须整棵拷下来**：推送那条路只认本机真实路径（清单按路径列、下载端点按路径分块
   * 取字节，见 `transfer`），而 SAF 给的是 `content://` —— Rust 侧没有 ContentResolver，
   * WebView 里也读不出字节。所以和 [`copyToCache`] 是同一条取舍：先用系统授权把字节搬进
   * `cacheDir/pick/`，再把**路径**交给推送。目录因此是"先整棵拷、再按目录推"，不是边传边读。
   *
   * **保留目录结构**：每一项按 provider 给的 `DISPLAY_NAME` 落成同名子目录/文件，相对路径
   * 就是用户看到的那棵树（对端收到的清单也是它）。名字仍过 [`stagedName`]：provider 给的名字
   * 是**别的应用的数据**，不能让它拼出 `../`。
   *
   * **读不到的子项跳过并计数**（`skipped`，界面会说一声）：一棵几千项的相册里有一张已经被删、
   * 或某个云端占位符取不下来，不该让整次发送失败 —— 这与桌面端 `collect_dir_manifest` 对
   * 读不到的项"跳过 + 计数"是同一条取舍。只有两种情况整条失败：根目录读不出来（用户点的就是
   * 它），以及**空间不足**（继续"跳过"只会假装发成功，还留下半棵目录）。一个文件都没有的
   * 目录也当场拒绝：清单里没有东西可推，`push_paths` 只会回一句更含糊的话。
   *
   * 空文件**不拒绝**（与 [`copyToCache`] 的单文件那条不同）：一个目录里放几个 0 字节的占位
   * 文件是正常内容，跳过它们等于悄悄改了用户要发的东西。
   */
  private fun copyTreeToCache(tree: Uri): JSObject {
    val resolver = activity.contentResolver
    val staging = File(activity.cacheDir, "pick")
    if (!staging.exists() && !staging.mkdirs()) {
      throw IllegalStateException(activity.getString(R.string.pick_cache_dir_failed, staging.absolutePath))
    }
    val rootId = try {
      DocumentsContract.getTreeDocumentId(tree)
    } catch (e: Exception) {
      throw IllegalStateException(activity.getString(R.string.pick_folder_read_failed, tree.toString()), e)
    }
    val rootUri = DocumentsContract.buildDocumentUriUsingTree(tree, rootId)
    val root = File(staging, UriStaging.uniqueName(staging, UriStaging.stagedName(UriStaging.displayNameOf(activity, rootUri), null, "文件夹")))
    if (!root.mkdirs()) {
      throw IllegalStateException(activity.getString(R.string.pick_cache_dir_failed, root.absolutePath))
    }

    var total = 0L
    var files = 0
    var skipped = 0
    val pending = ArrayDeque<Pair<String, File>>()
    // 有环 / 自引用的 provider（文档 id 指回祖先）：同一个 id 只展开一次，否则会无限深。
    val seen = HashSet<String>()
    pending.add(rootId to root)
    while (pending.isNotEmpty()) {
      val (docId, outDir) = pending.removeLast()
      if (!seen.add(docId)) {
        skipped++
        continue
      }
      val children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, docId)
      val cursor = try {
        resolver.query(children, CHILD_COLUMNS, null, null, null)
      } catch (_: Exception) {
        null
      }
      if (cursor == null) {
        if (docId == rootId) {
          root.deleteRecursively()
          throw IllegalStateException(activity.getString(R.string.pick_folder_read_failed, tree.toString()))
        }
        skipped++
        continue
      }
      try {
        val idCol = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_DOCUMENT_ID)
        if (idCol < 0) {
          if (docId == rootId) {
            root.deleteRecursively()
            throw IllegalStateException(activity.getString(R.string.pick_folder_read_failed, tree.toString()))
          }
          skipped++
          continue
        }
        val nameCol = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_DISPLAY_NAME)
        val mimeCol = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_MIME_TYPE)
        while (cursor.moveToNext()) {
          val childId = cursor.getString(idCol)
          if (childId == null) {
            skipped++
            continue
          }
          val rawName = if (nameCol >= 0 && !cursor.isNull(nameCol)) cursor.getString(nameCol) ?: "" else ""
          val mime = if (mimeCol >= 0 && !cursor.isNull(mimeCol)) cursor.getString(mimeCol) else null
          if (mime == DocumentsContract.Document.MIME_TYPE_DIR) {
            val sub = File(outDir, UriStaging.uniqueName(outDir, UriStaging.stagedName(rawName, null, "文件夹")))
            if (sub.mkdirs() || sub.isDirectory) {
              pending.add(childId to sub)
            } else {
              skipped++
            }
            continue
          }
          val out = File(outDir, UriStaging.uniqueName(outDir, UriStaging.stagedName(rawName, null, "文件")))
          try {
            val docUri = DocumentsContract.buildDocumentUriUsingTree(tree, childId)
            val input = resolver.openInputStream(docUri)
              ?: throw IllegalArgumentException(activity.getString(R.string.pick_read_failed, tree.toString()))
            input.use { ins ->
              out.outputStream().use { outs -> ins.copyTo(outs, UriStaging.COPY_BUFFER) }
            }
            total += out.length()
            files++
          } catch (e: Exception) {
            out.delete()
            if (UriStaging.isNoSpace(e)) {
              root.deleteRecursively()
              throw IllegalStateException(
                activity.getString(
                  R.string.pick_folder_copy_failed,
                  rawName.ifBlank { childId },
                  e.message ?: e.toString(),
                ),
                e,
              )
            }
            skipped++
          }
        }
      } finally {
        cursor.close()
      }
    }
    if (files == 0) {
      root.deleteRecursively()
      throw IllegalStateException(activity.getString(R.string.pick_folder_empty))
    }
    val obj = JSObject()
    obj.put("path", root.absolutePath)
    obj.put("name", root.name)
    obj.put("size", total)
    obj.put("mime", "")
    obj.put("isDir", true)
    obj.put("skipped", skipped)
    return obj
  }

  private companion object {
    /** 任意类型（`Intent.type` 的那两个通配符；写成常量是因为它出现在注释里会提前结束块注释）。 */
    const val ANY_TYPE = "*/*"

    /**
     * 列一层目录时要的几列：文档 id（继续往下走 / 开流）、显示名（落盘名）、MIME（分辨目录）。
     * `SIZE` 不要 —— 有些 provider 报 0 或干脆不给，大小一律以拷好的那份文件为准。
     */
    val CHILD_COLUMNS = arrayOf(
      DocumentsContract.Document.COLUMN_DOCUMENT_ID,
      DocumentsContract.Document.COLUMN_DISPLAY_NAME,
      DocumentsContract.Document.COLUMN_MIME_TYPE,
    )
  }
}