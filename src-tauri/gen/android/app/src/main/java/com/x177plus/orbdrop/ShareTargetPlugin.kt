package com.x177plus.orbdrop

import android.Manifest
import android.app.Activity
import android.net.Uri
import app.tauri.annotation.Command
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File

/**
 * 系统分享（相册图片 / 文件管理器文件）送进来的 URI 队列。
 *
 * `MainActivity` 在 `onCreate` / `onNewIntent` 里把 URI 放进来并通知界面（`window.__orbdropShare`）；
 * 界面随后调用插件命令 `takeShared`，把队列里的 URI 原样拷进 `cacheDir/pick/` 换成真实路径。
 * URI 的读授权只跟这一次 Intent 走，所以必须在 Activity 活着的时候立刻拷走（见 `UriStaging`）。
 */
internal object ShareInbox {
    private val queue = ArrayDeque<List<Uri>>()

    @Synchronized
    fun add(uris: List<Uri>) {
        if (uris.isNotEmpty()) queue.addLast(uris.toList())
    }

    /**
     * 取出目前所有待处理的 URI，并清空队列。
     * 一次全取：界面因重试/回调连调两次时，第二次拿到空表，不会把同一批 URI 重复拷一份。
     */
    @Synchronized
    fun take(): List<Uri> {
        val out = ArrayList<Uri>()
        while (queue.isNotEmpty()) out.addAll(queue.removeFirst())
        return out
    }
}

/**
 * 系统分享目标的 Android 插件（Rust 侧句柄见 `mobile.rs` 的 `share_plugin`）。
 *
 * 与 `PickFilePlugin` 同一条路：`content://` 在 WebView 的 JS 里读不出字节，而推送与图片消息
 * 只认本机真实路径，所以由原生在后台线程把 URI 拷成暂存文件，再把路径交回界面。
 */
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
class ShareTargetPlugin(private val activity: Activity) : Plugin(activity) {

    /** 权限申请期间挂起的分享结果：允许后对这批 vivo JPG 重试拷贝配对 MP4。 */
    private class PendingPairedTake(val invoke: Invoke, val result: JSObject, val pairs: List<Pair<Uri, File>>)

    private var pendingPairedTake: PendingPairedTake? = null

    /** 已由插件自己了结的 invoke id：迟到/重复的权限回调按它跳过，避免重复回包。 */
    private var settledTakeInvokeId: Long = -1L

    /** 以「先来后到」resolve 旧的挂起结果（若存在），保证旧 invoke 不会被遗弃。 */
    private fun settlePendingPairedTake() {
        val old = pendingPairedTake ?: return
        pendingPairedTake = null
        settledTakeInvokeId = old.invoke.id
        old.invoke.resolve(old.result)
    }

    @Command
    fun takeShared(invoke: Invoke) {
        val uris = ShareInbox.take()
        if (uris.isEmpty()) {
            settlePendingPairedTake()
            val out = JSObject()
            out.put("files", JSArray())
            invoke.resolve(out)
            return
        }
        // 分享可能是 1 GB 的视频或一批照片：拷字节不能占着 UI 线程（否则就是 ANR）。
        Thread {
            try {
                val files = JSArray()
                val pairedJpgs = ArrayList<Pair<Uri, File>>()
                for (uri in uris) {
                    val obj = UriStaging.copyToCache(activity, uri)
                    files.put(obj)
                    val staged = File(obj.getString("path"))
                    if (UriStaging.isVivoPairedJpg(staged)) pairedJpgs.add(uri to staged)
                }
                val out = JSObject()
                out.put("files", files)
                val needsPermission =
                    pairedJpgs.isNotEmpty() &&
                        pairedJpgs.any { UriStaging.needsPairedVideoPermission(activity, it.second) }
                activity.runOnUiThread {
                    if (needsPermission) {
                        val alias = pairedVideoPermissionAlias()
                        val old = pendingPairedTake
                        pendingPairedTake = PendingPairedTake(invoke, out, pairedJpgs)
                        // 同一插件重入：先了结旧的挂起结果，不覆盖字段丢引用。
                        if (old != null) {
                            settledTakeInvokeId = old.invoke.id
                            old.invoke.resolve(old.result)
                        }
                        try {
                            requestPermissionForAlias(alias, invoke, "pairedVideoPermission")
                        } catch (_: Exception) {
                            if (pendingPairedTake?.invoke?.id == invoke.id) {
                                pendingPairedTake = null
                                invoke.resolve(out)
                            }
                        }
                    } else {
                        settlePendingPairedTake()
                        invoke.resolve(out)
                    }
                }
            } catch (e: Exception) {
                activity.runOnUiThread {
                    settlePendingPairedTake()
                    invoke.reject(e.message ?: e.toString())
                }
            }
        }.start()
    }

    /** 媒体读权限申请回调：无论允许还是拒绝都 resolve 原分享结果；允许时后台重试配对拷贝。 */
    @PermissionCallback
    fun pairedVideoPermission(invoke: Invoke) {
        if (invoke.id == settledTakeInvokeId) return
        val pending = pendingPairedTake
        if (pending == null || pending.invoke.id != invoke.id) {
            settledTakeInvokeId = invoke.id
            invoke.reject(STALE_PENDING_MESSAGE)
            return
        }
        pendingPairedTake = null
        settledTakeInvokeId = invoke.id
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
                // 配对是尽力而为：不因失败挡住分享结果
            }
            activity.runOnUiThread { invoke.resolve(pending.result) }
        }.start()
    }
}
