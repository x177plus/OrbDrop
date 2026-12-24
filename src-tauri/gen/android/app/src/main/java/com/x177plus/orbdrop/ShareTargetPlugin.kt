package com.x177plus.orbdrop

import android.app.Activity
import android.net.Uri
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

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
@TauriPlugin
class ShareTargetPlugin(private val activity: Activity) : Plugin(activity) {

    @Command
    fun takeShared(invoke: Invoke) {
        val uris = ShareInbox.take()
        if (uris.isEmpty()) {
            val out = JSObject()
            out.put("files", JSArray())
            invoke.resolve(out)
            return
        }
        // 分享可能是 1 GB 的视频或一批照片：拷字节不能占着 UI 线程（否则就是 ANR）。
        Thread {
            try {
                val files = JSArray()
                for (uri in uris) {
                    files.put(UriStaging.copyToCache(activity, uri))
                }
                val out = JSObject()
                out.put("files", files)
                activity.runOnUiThread { invoke.resolve(out) }
            } catch (e: Exception) {
                activity.runOnUiThread { invoke.reject(e.message ?: e.toString()) }
            }
        }.start()
    }
}
