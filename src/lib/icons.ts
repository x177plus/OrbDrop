// 移动端图标：从 `design/orbdrop-mobile-prototype.html` 的 `<symbol>` 表机械搬运而来
// （原样保留每个图元的属性，包括那几处 `fill="currentColor" stroke="none"` 的实心点）。
// 没有搬原型的 `<use href="#i-x">`：Svelte 里直接渲染图元更省一层，也不再依赖 id 唯一性。

/** 一个 SVG 图元。属性原样来自原型，不做归一化。 */
export type IconPrim =
  | { readonly tag: "path"; readonly attrs: Readonly<Record<string, string>> }
  | { readonly tag: "circle"; readonly attrs: Readonly<Record<string, string>> }
  | { readonly tag: "rect"; readonly attrs: Readonly<Record<string, string>> };

/** 只读形态：让下面的 `as const satisfies` 能原样保住每个图元的字面量类型。 */
export interface IconDef {
  readonly viewBox: string;
  readonly prims: readonly IconPrim[];
}

export const ICONS = {
  "chat": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "rect",
        "attrs": {
          "x": "3.75",
          "y": "5.25",
          "width": "16.5",
          "height": "13.5",
          "rx": "4.25"
        }
      },
      {
        "tag": "circle",
        "attrs": {
          "cx": "8.6",
          "cy": "12",
          "r": "1.15",
          "fill": "currentColor",
          "stroke": "none"
        }
      },
      {
        "tag": "circle",
        "attrs": {
          "cx": "12",
          "cy": "12",
          "r": "1.15",
          "fill": "currentColor",
          "stroke": "none"
        }
      },
      {
        "tag": "circle",
        "attrs": {
          "cx": "15.4",
          "cy": "12",
          "r": "1.15",
          "fill": "currentColor",
          "stroke": "none"
        }
      }
    ]
  },
  "files": {
    "viewBox": "0 0 24 24",
    "prims": [
      { "tag": "path", "attrs": { "d": "M3 7.2a2 2 0 0 1 2-2h4.1a2 2 0 0 1 1.4.6l1.6 1.6H19a2 2 0 0 1 2 2v8.4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7.2Z" } },
      { "tag": "path", "attrs": { "d": "M3.4 11h17.2" } }
    ]
  },
  "devices": {
    "viewBox": "0 0 24 24",
    "prims": [
      { "tag": "rect", "attrs": { "x": "2.8", "y": "4.5", "width": "13.4", "height": "9.6", "rx": "1.8" } },
      { "tag": "path", "attrs": { "d": "M6.2 18.2h7.2M9.5 14.1v4.1" } },
      { "tag": "rect", "attrs": { "x": "16.7", "y": "9.3", "width": "4.5", "height": "9.9", "rx": "1.3" } }
    ]
  },
  "settings": {
    "viewBox": "0 0 24 24",
    "prims": [
      { "tag": "circle", "attrs": { "cx": "12", "cy": "12", "r": "3" } },
      { "tag": "path", "attrs": { "d": "M19.4 15a1.7 1.7 0 0 0 .34 1.87l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.7 1.7 0 0 0-1.87-.34 1.7 1.7 0 0 0-1 1.55V21a2 2 0 1 1-4 0v-.09a1.7 1.7 0 0 0-1-1.55 1.7 1.7 0 0 0-1.87.34l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.7 1.7 0 0 0 .34-1.87 1.7 1.7 0 0 0-1.55-1H3a2 2 0 1 1 0-4h.09a1.7 1.7 0 0 0 1.55-1 1.7 1.7 0 0 0-.34-1.87l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.7 1.7 0 0 0 1.87.34h.01a1.7 1.7 0 0 0 1-1.55V3a2 2 0 1 1 4 0v.09a1.7 1.7 0 0 0 1 1.55 1.7 1.7 0 0 0 1.87-.34l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.7 1.7 0 0 0-.34 1.87v.01a1.7 1.7 0 0 0 1.55 1H21a2 2 0 1 1 0 4h-.09a1.7 1.7 0 0 0-1.55 1Z" } }
    ]
  },
  "plus": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "path",
        "attrs": {
          "d": "M12 5v14M5 12h14"
        }
      }
    ]
  },
  "smile": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "circle",
        "attrs": {
          "cx": "12",
          "cy": "12",
          "r": "8.5"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M8.5 10.2h.01M15.5 10.2h.01"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M8.2 14.2c.9 1.4 2.2 2.2 3.8 2.2s2.9-.8 3.8-2.2"
        }
      }
    ]
  },
  "back": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "path",
        "attrs": {
          "d": "m15 5-7 7 7 7"
        }
      }
    ]
  },
  "chev": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "path",
        "attrs": {
          "d": "m9 5 7 7-7 7"
        }
      }
    ]
  },
  "edit": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "path",
        "attrs": {
          "d": "M4 20h4L18.5 9.5a2.8 2.8 0 0 0-4-4L4 16v4Z"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "m13 7 4 4"
        }
      }
    ]
  },
  "more": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "circle",
        "attrs": {
          "cx": "5",
          "cy": "12",
          "r": "1.6",
          "fill": "currentColor",
          "stroke": "none"
        }
      },
      {
        "tag": "circle",
        "attrs": {
          "cx": "12",
          "cy": "12",
          "r": "1.6",
          "fill": "currentColor",
          "stroke": "none"
        }
      },
      {
        "tag": "circle",
        "attrs": {
          "cx": "19",
          "cy": "12",
          "r": "1.6",
          "fill": "currentColor",
          "stroke": "none"
        }
      }
    ]
  },
  "send": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "path",
        "attrs": {
          "d": "M12 19V6"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "m6 12 6-6 6 6"
        }
      }
    ]
  },
  "check": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "path",
        "attrs": {
          "d": "m5 12.5 4.5 4.5L19 7"
        }
      }
    ]
  },
  "x": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "path",
        "attrs": {
          "d": "M6 6l12 12M18 6 6 18"
        }
      }
    ]
  },
  "copy": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "rect",
        "attrs": {
          "x": "9",
          "y": "9",
          "width": "11",
          "height": "11",
          "rx": "2.2"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M5.5 15V6.5a2 2 0 0 1 2-2H15"
        }
      }
    ]
  },
  "quote": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "path",
        "attrs": {
          "d": "M9.5 7H5v5h3c0 1.8-.9 2.8-2.8 3.2V17c3.2-.2 4.3-2.2 4.3-5V7Z"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M19 7h-4.5v5h3c0 1.8-.9 2.8-2.8 3.2V17c3.2-.2 4.3-2.2 4.3-5V7Z"
        }
      }
    ]
  },
  "share": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "circle",
        "attrs": {
          "cx": "6",
          "cy": "12",
          "r": "2.4"
        }
      },
      {
        "tag": "circle",
        "attrs": {
          "cx": "18",
          "cy": "6",
          "r": "2.4"
        }
      },
      {
        "tag": "circle",
        "attrs": {
          "cx": "18",
          "cy": "18",
          "r": "2.4"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M8.2 10.9 15.8 7.1M8.2 13.1l7.6 3.8"
        }
      }
    ]
  },
  "trash": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "path",
        "attrs": {
          "d": "M4 7h16M9 7V5h6v2M6 7l1 13h10l1-13"
        }
      }
    ]
  },
  "folder": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "path",
        "attrs": {
          "d": "M3 7.5A2 2 0 0 1 5 5.5h4l2 2.4h6a2 2 0 0 1 2 2v8.6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"
        }
      }
    ]
  },
  "file": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "path",
        "attrs": {
          "d": "M6 3h8l5 5v13H6V3Z"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M14 3v5h5"
        }
      }
    ]
  },
  "image": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "rect",
        "attrs": {
          "x": "3.5",
          "y": "5",
          "width": "17",
          "height": "14",
          "rx": "2.2"
        }
      },
      {
        "tag": "circle",
        "attrs": {
          "cx": "9",
          "cy": "10",
          "r": "1.6"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "m5 17 4.5-4.5L13 16l3-2.5L20.5 18"
        }
      }
    ]
  },
  "zip": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "rect",
        "attrs": {
          "x": "5",
          "y": "4",
          "width": "14",
          "height": "6",
          "rx": "1.6"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M6.5 10v8a2 2 0 0 0 2 2h7a2 2 0 0 0 2-2v-8"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M12 3v7"
        }
      }
    ]
  },
  "apps": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "rect",
        "attrs": {
          "x": "4",
          "y": "4",
          "width": "7",
          "height": "7",
          "rx": "1.8"
        }
      },
      {
        "tag": "rect",
        "attrs": {
          "x": "13",
          "y": "4",
          "width": "7",
          "height": "7",
          "rx": "1.8"
        }
      },
      {
        "tag": "rect",
        "attrs": {
          "x": "4",
          "y": "13",
          "width": "7",
          "height": "7",
          "rx": "1.8"
        }
      },
      {
        "tag": "rect",
        "attrs": {
          "x": "13",
          "y": "13",
          "width": "7",
          "height": "7",
          "rx": "1.8"
        }
      }
    ]
  },
  "download": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "path",
        "attrs": {
          "d": "M12 4v10"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "m8 10 4 4 4-4"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M5 19h14"
        }
      }
    ]
  },
  "link": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "path",
        "attrs": {
          "d": "M9.5 14.5 14.5 9.5"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M8 11 5.5 13.5a3.5 3.5 0 0 0 5 5L13 16"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "m16 13 2.5-2.5a3.5 3.5 0 0 0-5-5L11 8"
        }
      }
    ]
  },
  "refresh": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "path",
        "attrs": {
          "d": "M4 12a8 8 0 0 1 13.7-5.7L20 8"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M20 4v4h-4"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M20 12a8 8 0 0 1-13.7 5.7L4 16"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M4 20v-4h4"
        }
      }
    ]
  },
  "bell": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "path",
        "attrs": {
          "d": "M18 15V10a6 6 0 1 0-12 0v5l-1.5 3h15z"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M10 21h4"
        }
      }
    ]
  },
  "monitor": {
    "viewBox": "0 0 24 24",
    "prims": [
      { "tag": "rect", "attrs": { "x": "2.8", "y": "4.5", "width": "13.4", "height": "9.6", "rx": "1.8" } },
      { "tag": "path", "attrs": { "d": "M6.2 18.2h7.2M9.5 14.1v4.1" } },
      { "tag": "rect", "attrs": { "x": "16.7", "y": "9.3", "width": "4.5", "height": "9.9", "rx": "1.3" } }
    ]
  },
  "phone": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "rect",
        "attrs": {
          "x": "7",
          "y": "2.5",
          "width": "10",
          "height": "19",
          "rx": "2.6"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M11 18.5h2"
        }
      }
    ]
  },
  "bc": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "path",
        "attrs": {
          "d": "M18.5 5.5 6.5 9.5H5a1.5 1.5 0 0 0-1.5 1.5v2A1.5 1.5 0 0 0 5 14.5h1.5l12 4V5.5Z"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M8 14.8V18a1.6 1.6 0 0 0 1.6 1.6h1.2"
        }
      }
    ]
  },
  "group": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "path",
        "attrs": {
          "d": "M16 19v-1a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v1"
        }
      },
      {
        "tag": "circle",
        "attrs": {
          "cx": "9",
          "cy": "7",
          "r": "3"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M22 19v-1a4 4 0 0 0-3-3.87"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M16 4.13a4 4 0 0 1 0 7.75"
        }
      }
    ]
  },
  "inbox": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "path",
        "attrs": {
          "d": "M3 13h5l1.5 3h5L16 13h5"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M5.5 5h13l2.5 8v5a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-5z"
        }
      }
    ]
  },
  "warning": {
    "viewBox": "0 0 24 24",
    "prims": [
      { "tag": "path", "attrs": { "d": "M12 9v4M12 17h.01M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0Z" } }
    ]
  },
  "lock": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "rect",
        "attrs": {
          "x": "5",
          "y": "10",
          "width": "14",
          "height": "10",
          "rx": "2.2"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M8 10V7a4 4 0 0 1 8 0v3"
        }
      }
    ]
  },
  "stop": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "circle",
        "attrs": {
          "cx": "12",
          "cy": "12",
          "r": "9"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M9 9h6v6H9z"
        }
      }
    ]
  },
  "search": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "circle",
        "attrs": {
          "cx": "11",
          "cy": "11",
          "r": "6.5"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "m16 16 4.5 4.5"
        }
      }
    ]
  },
  "clipboard": {
    "viewBox": "0 0 24 24",
    "prims": [
      { "tag": "rect", "attrs": { "x": "5", "y": "5", "width": "14", "height": "15.5", "rx": "2.8" } },
      { "tag": "rect", "attrs": { "x": "8.5", "y": "3", "width": "7", "height": "4", "rx": "1.6" } },
      { "tag": "path", "attrs": { "d": "M9 11.5h6M9 15h4" } }
    ]
  },
  "livephoto": {
    "viewBox": "0 0 24 24",
    "prims": [
      { "tag": "circle", "attrs": { "cx": "12", "cy": "12", "r": "2.2", "fill": "currentColor", "stroke": "none" } },
      { "tag": "circle", "attrs": { "cx": "12", "cy": "12", "r": "6", "fill": "none" } },
      { "tag": "circle", "attrs": { "cx": "12", "cy": "12", "r": "10", "fill": "none" } }
    ]
  },
  "globe": {
    "viewBox": "0 0 24 24",
    "prims": [
      {
        "tag": "circle",
        "attrs": {
          "cx": "12",
          "cy": "12",
          "r": "8.5"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M3.5 12h17"
        }
      },
      {
        "tag": "path",
        "attrs": {
          "d": "M12 3.5c2.5 2.3 3.8 5.3 3.8 8.5S14.5 18.2 12 20.5c-2.5-2.3-3.8-5.3-3.8-8.5S9.5 5.8 12 3.5Z"
        }
      }
    ]
  }
} as const satisfies Record<string, IconDef>;

export type IconName = keyof typeof ICONS;

/** 把图元表拼成静态 `<svg>` 字符串（给 non-Svelte 的 DOM 构造用，如输入区芯片开关）。 */
export function iconSvg(name: IconName, cls = ""): string {
  const def = ICONS[name];
  const prims = def.prims
    .map((p) => {
      const attrs = Object.entries(p.attrs)
        .map(([k, v]) => `${k}="${v}"`)
        .join(" ");
      return `<${p.tag} ${attrs}></${p.tag}>`;
    })
    .join("");
  return `<svg class="ic${cls ? ` ${cls}` : ""}" viewBox="${def.viewBox}" aria-hidden="true">${prims}</svg>`;
}
