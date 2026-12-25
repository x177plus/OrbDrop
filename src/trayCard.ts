import { mount } from "svelte";
import "./styles/design-tokens.css";
import "./styles/tray-card.css";
import TrayCard from "$lib/components/TrayCard.svelte";

// 独立的多页入口（`tray-card.html`）：挂载托盘悬停卡片组件。窗口由后端 Windows
// 托盘 `Enter` 懒创建，载荷通过 `tray_card_state` 与 `orb://tray_card` 事件传入。
const target = document.getElementById("tray-card-app");
if (target) mount(TrayCard, { target });
