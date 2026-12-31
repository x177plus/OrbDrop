<script lang="ts">
  import "./mobile.css";
  import "../styles/scrollbars.css";
  import "../styles/design-tokens.css";
  // 后端事件的移动端登记处（推送/配对这几族在桌面端写在 `App.svelte` 里，移动端原先一条没接，
  // 见 `events.ts` 的说明）。模块级副作用，引一次就够。
  import "./events";
  import { onMount, tick } from "svelte";
  import Icon from "$lib/components/Icon.svelte";
  import ClipboardSyncButton from "$lib/components/ClipboardSyncButton.svelte";
  import HintLayer from "$lib/components/HintLayer.svelte";
  import NameTipLayer from "./components/NameTipLayer.svelte";
  import { handleNameTipClick } from "./nameTip.svelte";
  import { rememberScrollPosition, restoreScrollPosition } from "$lib/scrollMemory";
  import { tablist } from "$lib/roving";
  import Toasts from "./components/Toasts.svelte";
  import SheetHost from "./SheetHost.svelte";
  import ConvosTab from "./tabs/ConvosTab.svelte";
  import FilesTab from "./tabs/FilesTab.svelte";
  import DevicesTab from "./tabs/DevicesTab.svelte";
  import SettingsTab from "./tabs/SettingsTab.svelte";
  import ChatScreen from "./ChatScreen.svelte";
  import { createLongPress } from "./longPress";
  import * as store from "./store.svelte";
  import * as api from "$lib/api";
  import { adoptLanguagePreference, appBrandName, t } from "$lib/i18n.svelte";
  import * as chat from "$lib/stores/chat.svelte";
  import * as devices from "$lib/stores/devices.svelte";
  import * as sharesStore from "$lib/stores/shares.svelte";
  import * as upd from "$lib/stores/update.svelte";
  import { loadPlatform } from "$lib/stores/platform.svelte";
  import { modalLayerState, searchShortcutKey } from "$lib/keyboard";
  import type { IconName } from "$lib/icons";

  const tab = $derived(store.currentTab());
  const chatThread = $derived(chat.activeThread());
  const chatHeader = $derived(chat.headerInfo(chatThread));
  let mainEl = $state<HTMLElement | null>(null);
  /** 移动端四个页签与文件三段各自记滚动位置；会话详情有自己的聊天滚动区。 */
  const mainScrollKey = $derived.by((): string | null => {
    if (chatThread) return null;
    if (tab === "files") return `mobile:files:${store.currentSeg()}`;
    return `mobile:${tab}`;
  });
  let mainScrollRestoring = false;
  let mainScrollRestoreSeq = 0;
  let lastMainScrollKey: string | null = null;
  function rememberMainScroll() {
    if (mainScrollRestoring || !mainScrollKey || !mainEl) return;
    rememberScrollPosition(mainScrollKey, mainEl.scrollTop);
  }
  /** 文件分段在同一个事件里同步换子树，浏览器会先触发一次 scrollTop=0；切换前先存好旧位置。 */
  function beforeMainSegChange() {
    if (chatThread || tab !== "files" || mainScrollRestoring || !mainScrollKey || !mainEl) return;
    rememberScrollPosition(mainScrollKey, mainEl.scrollTop);
    mainScrollRestoring = true;
  }
  $effect(() => {
    store.setBeforeSegChange(beforeMainSegChange);
    return () => store.setBeforeSegChange(null);
  });
  $effect(() => {
    const key = mainScrollKey;
    if (key === lastMainScrollKey) return;
    lastMainScrollKey = key;
    const seq = ++mainScrollRestoreSeq;
    if (!key) {
      mainScrollRestoring = false;
      return;
    }
    mainScrollRestoring = true;
    void tick().then(() => {
      if (seq !== mainScrollRestoreSeq) return;
      restoreScrollPosition(mainEl, key);
      requestAnimationFrame(() => {
        if (seq === mainScrollRestoreSeq) mainScrollRestoring = false;
      });
    });
  });
  const sheet = $derived(store.currentSheet());
  /** 各 tab 实例：物理键盘 Ctrl+K / Ctrl+F 需要调用当前页的「展开搜索」入口。 */
  let convosTab: ReturnType<typeof ConvosTab> | null = $state(null);
  let filesTab: ReturnType<typeof FilesTab> | null = $state(null);
  let devicesTab: ReturnType<typeof DevicesTab> | null = $state(null);

  /** 拨到会话列表路由并等 `hashchange` 同步与目标页挂载；当前在聊天页时同时退回列表。 */
  async function showConvosListForSearch(): Promise<void> {
    if (location.hash !== "#/convos") {
      await new Promise<void>((resolve) => {
        const onHash = () => {
          window.removeEventListener("hashchange", onHash);
          resolve();
        };
        window.addEventListener("hashchange", onHash);
        store.navigateTab("convos");
      });
    }
    await tick();
  }

  /** Ctrl+K / ⌘K：任意页面落到会话页并展开「最近会话」行内搜索。 */
  async function openConvoInlineSearch(): Promise<void> {
    await showConvosListForSearch();
    await convosTab?.openSearch();
  }

  /** 打开当前会话「查找聊天记录」底板并确保输入框拿到焦点。 */
  async function openChatSearchSheet(key: string): Promise<void> {
    store.openSheet({ kind: "chatSearch", key });
    await tick();
    requestAnimationFrame(() => {
      document.querySelector<HTMLInputElement>("#chatSearchInput")?.focus({ preventScroll: true });
    });
  }

  /** Ctrl+F / ⌘F：搜索当前页面；当前页无搜索入口时回退会话全局搜索。 */
  async function openCurrentPageSearch(): Promise<void> {
    const active = chat.activeThread();
    if (active) {
      await openChatSearchSheet(active.key);
      return;
    }
    if (store.currentTab() === "convos") {
      await convosTab?.openSearch();
      return;
    }
    if (store.currentTab() === "devices") {
      if (await devicesTab?.openSearch()) return;
      await openConvoInlineSearch();
      return;
    }
    if (store.currentTab() === "files") {
      if (await filesTab?.openSearch()) return;
      await openConvoInlineSearch();
      return;
    }
    // 设置等没有搜索入口的页面：回退会话页全局行内搜索
    await openConvoInlineSearch();
  }

  // 「会话」页签那颗角标 = 未读 + 还没确认的群邀请（见 `convoBadgeTotal`）：邀请卡只画在
  // 「会话」页里，不计数的话停在别的页时它就完全没有提示。
  const convoBadge = $derived(chat.convoBadgeTotal());
  const pending = $derived(store.pendingInvites().length);
  /** 顶部摘要里的「进行中」：会话推送 + 浏览里正在下载的对端文件。 */
  const activeFiles = $derived(store.activeFileCount());
  /** 底部「文件」与文件页「收件」共用的未处理数（待接收 + 进行中）。 */
  const fileOpenCount = $derived(store.fileOpenCount());
  const inboxCount = $derived(store.getInbox().length);
  const onlineCount = $derived(devices.getDevices().filter((d) => d.connected).length);
  const deviceCount = $derived(devices.getDevices().length);
  const addr = $derived(store.getLocalAddr());
  /**
   * 「设置」页签的更新角标：有可用新版就挂一颗 `1`。与设置页里那格「版本与更新」同一份状态；
   * 按过「稍后」也照挂（那是"不再自动弹"，不是"没有更新"）。
   */
  const updateBadge = $derived(upd.updateBadge());

  /**
   * 启动时的静默检查发现新版 → **主动弹一张底板**（后端 `check(force = false)`，起来 8 秒后跑，
   * 见 `src-tauri/src/update/mod.rs` 的 `init`/`check`）。移动端没有桌面那组右下角气泡，
   * 这张板就是它的通知位；设置页「版本与更新」那格照旧是同一份状态。
   *
   * **只在没有别的底板时弹**：配对邀请（有效期 60 秒）也占着同一个槽位，那种时候它优先 ——
   * 这张板等它关掉之后自己会补上（`currentSheet` 一变这个 effect 就重跑）。
   * 「稍后」按过之后这一版就不再自动弹（记在 `dismissedVersion` 里、后端落盘），
   * 更新的一版仍然会弹。
   */
  $effect(() => {
    if (upd.updatePrompt() && !store.currentSheet()) store.openSheet({ kind: "update" });
  });

  /**
   * 底板一开，最上面状态栏露出的那一层窗口底色也跟着遮罩变暗。
   *
   * 页面里的 `.scrim` 是 WebView 内的绝对定位层，而 WebView 被 `MainActivity` 按系统栏
   * inset 缩过边 —— `inset: 0` 也只能到 WebView 边界，状态栏那一条会保持白色。这里交给原生
   * 换窗口底色（`sheet_scrim` / `SheetScrimPlugin`）；失败静默，底板本身不受影响。导航栏在
   * 部分 ROM 上是系统自己画的，不跟这一层走。
   *
   * 依赖写成 `!!sheet`（而不是 `sheet` 对象）：换一张底板时状态栏不需要重算。
   */
  $effect(() => {
    void api.setSheetScrim(!!sheet).catch(() => {});
  });

  /** 顶部那一行：标题、副标题、右侧动作 —— 四个 tab 各一份，与原型一致。 */
  const bar = $derived.by((): { title: string; sub: string; act?: { icon: IconName; label: string; run: () => void } } => {
    if (tab === "convos") {
      return {
        title: t("会话"),
        sub: t("{online} 台在线 · {total} 台设备", { online: onlineCount, total: deviceCount }),
        act: { icon: "plus", label: t("新建会话"), run: () => store.openSheet({ kind: "convo" }) },
      };
    }
    if (tab === "files") {
      const seg = store.currentSeg();
      const sub =
        seg === "inbox"
          ? activeFiles > 0
            ? t("{pending} 个待接收 · {active} 个进行中 · {inbox} 个已接收", { pending, active: activeFiles, inbox: inboxCount })
            : t("{pending} 个待接收 · {inbox} 个已接收", { pending, inbox: inboxCount })
          : seg === "local"
            ? t("{n} 项共享", { n: sharesStore.getShares().length })
            : t("{n} 台设备可浏览", { n: onlineCount });
      return {
        title: t("文件"),
        sub,
        act: { icon: "refresh", label: t("刷新"), run: () => void refreshAll() },
      };
    }
    if (tab === "devices") {
      // 与桌面端 `panelAction` 一致：设备页顶部已有「配对设备 / 新建会话」两颗整宽按钮，
      // 标题栏不再重复挂一颗 `+`（手动添加入口在「配对设备」里，见 AddDeviceSheet）。
      return {
        title: t("设备"),
        sub: addr
          ? addr.ip
            ? t("本机 · {addr}:{port}", { addr: addr.ip, port: addr.port })
            : t("本机 · {addr}", { addr: t("未获取到地址") })
          : t("本机"),
      };
    }
    return {
      title: t("设置"),
      sub: t("{brand} v{version} · 局域网文件共享", { brand: appBrandName(), version: upd.getUpdateState()?.current ?? "…" }),
    };
  });

  const tabs = $derived([
    { id: "convos", label: t("会话"), icon: "chat" },
    { id: "files", label: t("文件"), icon: "files" },
    { id: "devices", label: t("设备"), icon: "devices" },
    { id: "settings", label: t("设置"), icon: "settings" },
  ] as const);

  /** 长按会话页的 appbar = 会话操作（移动端没有右键，与列表行同一套手势）。 */
  const chatActionsPress = createLongPress(() => {
    if (chatThread) store.openSheet({ kind: "chatActions", key: chatThread.key });
  });

  function startChatActionsPress(e: PointerEvent): void {
    if (!chatThread || (e.target as Element | null)?.closest("button:not(.ab-title-btn)")) return;
    chatActionsPress.start(e);
  }

  function endChatActionsPress(): void {
    chatActionsPress.end();
  }

  /** 一次把四处数据拉齐（下拉刷新没有：桌面端也没有，靠这颗按钮与后端事件）。 */
  async function refreshAll(): Promise<void> {
    await Promise.all([devices.loadDevices(), chat.refresh(), sharesStore.loadShares(), store.loadInbox()]);
    store.toast(t("已刷新"), "refresh");
  }

  onMount(() => {
    // 平台探测（`runtimeInfo`）：设置页据此隐藏"每次选择位置"（安卓的选择器给的是
    // `content://`，写不进去）。不阻塞启动，回来之后文案/选项自动重算。
    void loadPlatform();
    // 路由真相就是 hash：安卓的返回键走 webview 历史栈时，这一条链不用另写一套。
    // 安卓返回键：MainActivity 注册的回调会调 `window.__orbdropBack`（见那个 Kotlin 文件）。
    // 顺序就是"从最上面一层开始收"：底板 → 会话页 → 非首层 tab；都没有才返回 false，
    // 让原生那边按平台惯例退出应用。桌面端永远不会调用它（没有那段 Kotlin）。
    (window as unknown as Record<string, unknown>).__orbdropBack = () => {
      // 最上面一层先收：会话里那颗「复制」小气泡（它自己挂在 ChatScreen 上）。
      if (store.runBackCloser()) return true;
      if (store.currentSheet()) {
        store.closeSheet();
        return true;
      }
      if (store.openChatKey()) {
        store.navigateBackToList();
        return true;
      }
      if (store.currentTab() !== "convos") {
        store.navigateTab("convos");
        return true;
      }
      return false;
    };

    /**
     * 点**消息通知**进来的落点（`MainActivity.deliverPendingConvo` 调它，见那一段 Kotlin）：
     * 返回 `true` = 进去了，别的地方不用管；`false` = 这条键现在进不去（后端那份 id 对应的
     * 会话不在了），原生那边会隔一会儿再试。
     *
     * 后端只给 `kind` + `id`（键的拼法是这边的事，见 `chat.convoKeyOf`）。先把 tab 拨到「会话」：
     * 从「文件」页点了通知进来，返回键该退回会话列表，而不是退回文件页。
     */
    (window as unknown as Record<string, unknown>).__orbdropOpen = (kind: string, id: string) => {
      const key = chat.convoKeyOf(kind, id);
      if (!key) return false;
      store.navigateTab("convos");
      store.navigateChat(key);
      return true;
    };

    /**
     * 系统分享（相册 / 文件管理器「分享到 OrbDrop」）进来的入口：`MainActivity.deliverPendingShare`
     * 调它，见 `captureShare` / `deliverPendingShare` 那两段 Kotlin。返回 `true` = 原生别再叫了，
     * 真正的取件（`take_shared_files` 拷进缓存）与选目标底板在 `store.receiveSharedFiles` 里。
     *
     * 串成一条链：原生可能因为重试/多个触发点连调几次，且上一批还在拷时又来新分享；前一次
     * 取空队列后，后一次取到空表就直接返回，不会把同一批重复处理。
     */
    let shareChain: Promise<void> = Promise.resolve();
    (window as unknown as Record<string, unknown>).__orbdropShare = () => {
      shareChain = shareChain
        .then(() => store.receiveSharedFiles())
        .catch((e) => store.failed(t("准备分享内容"), e));
      return true;
    };

    const sync = () => {
      const h = location.hash || "#/convos";
      const chatPrefix = "#/chat/";
      if (h.startsWith(chatPrefix)) {
        let key = h.slice(chatPrefix.length);
        try {
          key = decodeURIComponent(key);
        } catch {
          // 键里的 % 不是转义就走原样：非法键会由 `chat.activeThread` 判空，退回列表。
        }
        // 会话详情永远挂在「会话」页签下：footer 常驻，退回去落在会话列表。
        store.setTab("convos");
        // 这里是移动端唯一的会话打开入口（调用方只拨 hash）；同一会话重复进入时
        // openConversation 自己会跳过未读起点重算。
        chat.openConversation(key);
        return;
      }
      store.setTab(h.replace(/^#\//, ""));
      chat.backToList();
    };
    window.addEventListener("hashchange", sync);
    if (!location.hash) location.hash = "#/convos";
    sync();

    // 物理键盘快捷键（Android 外接键盘 / 平板键盘也可用）：
    // - Ctrl+K / ⌘K：切到会话页展开「最近会话」行内全局搜索（聊天中先退回列表）。
    // - Ctrl+F / ⌘F：搜索当前页面 —— 聊天中打开当前会话「查找聊天记录」底板；设备/文件按当前页签
    //   展开搜索；会话页走行内全局搜索；设置等无入口页与低于阈值的页签回退会话全局搜索。
    // 已有「查找聊天记录」底板时只把焦点送回输入框；其他底板/弹窗/大图/菜单不叠层。
    const onSearchShortcut = (e: KeyboardEvent) => {
      const key = searchShortcutKey(e);
      if (!key) return;
      const modal = modalLayerState();
      if (modal.search) {
        const input = modal.search.querySelector<HTMLInputElement>("#chatSearchInput");
        if (input) {
          e.preventDefault();
          input.focus({ preventScroll: true });
        }
        return;
      }
      if (modal.any || store.currentSheet()) return;
      e.preventDefault();
      if (key === "k") void openConvoInlineSearch();
      else void openCurrentPageSearch();
    };
    document.addEventListener("keydown", onSearchShortcut);

    // 回到前台 → 通知后端立刻探活 + 唤醒长连接拨号（`app_foreground`）。
    // 三条触发路径共用同一个后端幂等入口（内部有防抖）：Tauri 窗口事件 Resumed / Focused(true)、
    // Android `MainActivity.onResume`（调 `window.__orbdropForeground`）、以及这里的
    // `visibilitychange`。部分 OEM 的 Activity 重建 / 冻结恢复路径上窗口事件可能漏发或迟到，
    // WebView 恢复可见这一条用来兜底，不能只依赖其中一条。
    (window as unknown as Record<string, unknown>).__orbdropForeground = () => {
      void api.appForeground().catch(() => {});
      return true;
    };
    const onVisibility = () => {
      if (document.visibilityState === "visible") void api.appForeground().catch(() => {});
    };
    document.addEventListener("visibilitychange", onVisibility);

    void devices.loadDevices();
    void chat.refresh();
    // 本机共享项在启动时就拉：文件页「本机」段角标与顶栏共享数不该等切到那一段才出现。
    void sharesStore.loadShares();
    void store.loadInbox();
    void store.loadLocalAddr();
    // 语言配置优先于 localStorage 的上一份（首帧已按后者渲染，这里只是对齐）。
    void api.getSettings().then((s) => adoptLanguagePreference(s.language)).catch(() => {});
    // 自更新那份状态：**从启动就订阅**（设置页挂载时也会叫一次，那个是幂等的）——
    // 启动那次静默检查的结论要能落在这张板上，而不是等用户先点进设置页才第一次听说。
    void upd.watchUpdate();
    // 首次运行引导（F-87）：装完那一刻国产 ROM 的「应用启动管理」会在后台把进程冻掉，而通知栏
    // 那条常驻通知照旧挂着（用户看不出毛病）。只问一次，记在配置里 —— 见 `store.offerKeepAliveGuide`。
    void store.offerKeepAliveGuide();
    return () => {
      window.removeEventListener("hashchange", sync);
      document.removeEventListener("keydown", onSearchShortcut);
      document.removeEventListener("visibilitychange", onVisibility);
      delete (window as unknown as Record<string, unknown>).__orbdropBack;
      delete (window as unknown as Record<string, unknown>).__orbdropOpen;
      delete (window as unknown as Record<string, unknown>).__orbdropShare;
      delete (window as unknown as Record<string, unknown>).__orbdropForeground;
    };
  });
</script>

<div class="app">
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <header
    class="appbar"
    class:is-chat={!!chatThread}
    class:has-two-acts={!!chatThread && chatThread.mode === "direct" && !chatHeader.localSend}
    onpointerdown={startChatActionsPress}
    onpointermove={(e) => chatActionsPress.move(e)}
    onpointerup={endChatActionsPress}
    onpointercancel={endChatActionsPress}
    onpointerleave={endChatActionsPress}
    oncontextmenu={(e) => {
      if (chatThread) e.preventDefault();
    }}
  >
    {#if chatThread}
      <button class="icon-btn" type="button" aria-label={t("返回会话列表")} onclick={() => store.navigateBackToList()}>
        <Icon name="back" />
      </button>
      <div class="ab-main ab-chatmain">
        <div class="ab-chatline">
          <h1 class="ab-title" class:is-offline={chatHeader.offline}>
            <button
              class="ab-title-btn"
              type="button"
              title={chatHeader.offline ? `${chatThread.title} · ${t('离线')}` : chatThread.title}
              onclick={(e) => {
                if (chatActionsPress.consumed()) return;
                handleNameTipClick(e, chatThread.title);
              }}
            >{chatThread.title}</button>
          </h1>
          {#if chatHeader.localSend}
            <span class="ls-badge" title="LocalSend">LS</span>
          {/if}
          {#if chatThread.participants.length > 1}
            <span class="ab-chatcount">{t("{n} 台", { n: chatThread.participants.length })}</span>
          {/if}
        </div>
        <p class="ab-sub ab-chatsub">
          {#if chatHeader.chip}
            <span class="cv-chip {chatHeader.chip.tone}">
              <i class="dot {chatHeader.chip.dot} {chatHeader.chip.solid ? 'solid' : ''}" aria-hidden="true"></i>{chatHeader.chip.label}
            </span>
          {:else}
            <span class="ab-chatsubtext">{chatHeader.sub}</span>
          {/if}
          {#if chatThread.mode === "direct" && !chatHeader.localSend}
            <ClipboardSyncButton
              peerId={chatThread.participants[0] ?? ""}
              mobile
              onToast={(msg) => store.toast(msg)}
            />
          {/if}
        </p>
      </div>
      <div class="ab-chatacts">
        {#if chatThread.mode === "direct" && !chatHeader.localSend}
          <button
            class="icon-btn"
            type="button"
            aria-label={t("再加几台一起发")}
            title={t("再加几台：选到两台以上就成为一个多台会话（群发或群聊）")}
            onclick={() => store.openSheet({ kind: "convo", seed: chatThread.participants })}
          >
            <Icon name="plus" />
          </button>
        {/if}
        <button
          class="icon-btn"
          type="button"
          aria-label={t("会话操作")}
          title={t("会话操作")}
          onclick={() => store.openSheet({ kind: "chatActions", key: chatThread.key })}
        >
          <Icon name="more" />
        </button>
      </div>
    {:else}
      <div class="ab-main">
        <h1 class="ab-title">{bar.title}</h1>
        <p class="ab-sub">{bar.sub}</p>
      </div>
      {#if bar.act}
        <div class="ab-acts">
          <button class="icon-btn" type="button" aria-label={bar.act.label} onclick={bar.act.run}>
            <Icon name={bar.act.icon} />
          </button>
        </div>
      {/if}
    {/if}
  </header>

  <div class="appmain" class:is-chat={!!chatThread} bind:this={mainEl} onscroll={rememberMainScroll}>
    {#if chatThread}
      <div class="chat-host">
        <ChatScreen convoKey={chatThread.key} />
      </div>
    {:else if tab === "convos"}
      <ConvosTab bind:this={convosTab} />
    {:else if tab === "files"}
      <FilesTab bind:this={filesTab} />
    {:else if tab === "devices"}
      <DevicesTab bind:this={devicesTab} />
    {:else}
      <SettingsTab />
    {/if}
  </div>

  <!-- 用 div 而不是 nav：`role="tablist"` 会顶掉 `<nav>` 自己的 landmark 语义，屏幕阅读器
       里就少了一个导航地标（a11y 检查也会报）。原型把它写在 `<nav>` 上，这里改掉。 -->
  <div class="tabbar" role="tablist" aria-label={t("主导航")} use:tablist>
    {#each tabs as t (t.id)}
      <button
        class="tab-item"
        class:active={tab === t.id}
        type="button"
        role="tab"
        aria-selected={tab === t.id}
        onclick={() => store.navigateTab(t.id)}
      >
        <span class="ti-ic">
          <Icon name={t.icon} />
          {#if t.id === "convos" && convoBadge > 0}
            <span class="ti-badge">{convoBadge > 99 ? "99+" : convoBadge}</span>
          {:else if t.id === "files" && fileOpenCount > 0}
            <span class="ti-badge hot">{fileOpenCount > 99 ? "99+" : fileOpenCount}</span>
          {:else if t.id === "settings" && updateBadge > 0}
            <span class="ti-badge">{updateBadge}</span>
          {/if}
        </span>
        <span class="ti-lb">{t.label}</span>
      </button>
    {/each}
  </div>

  {#if sheet}
    <SheetHost {sheet} onClose={() => store.closeSheet()} />
  {/if}

  <HintLayer />
  <NameTipLayer />
  <Toasts />
</div>