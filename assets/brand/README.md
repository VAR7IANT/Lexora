# Lexora 图标

两个对话泡拼成的 S，上浅绿 `#85AC92`，下深绿 `#28635B`。

| 文件 | 用途 |
| --- | --- |
| `lexora.svg` | 主图标，透明底（Windows 应用图标、40px 及以上） |
| `lexora-16.svg` `lexora-24.svg` `lexora-32.svg` | 小尺寸彩色版，中间缝隙按尺寸加宽，16px 下约 2 像素 |
| `lexora-mono-16.svg` `lexora-mono-24.svg` `lexora-mono-32.svg` | 单色版（`currentColor`），给托盘、语言栏和 macOS 菜单栏模板图标 |
| `lexora-macos.svg` | macOS 圆角方底版 |

由这些 SVG 生成的产物：

- `clients/windows/res/lexora.ico`：16 / 20 / 24 / 32 / 40 / 48 / 64 / 256，≤ 32px 用小尺寸版，256 为 PNG 压缩，其余为 32 位 BMP。
- `clients/windows/res/lexora-tray-light.ico` / `lexora-tray-dark.ico`：单色版的 `#1C1C1C` 和白色版，16 / 20 / 24 / 32 / 40 / 48，给任务栏输入指示器分别在浅色、深色任务栏下使用。
- `clients/macos/Resources/Lexora.icns`：由 `lexora-macos.svg` 生成。
- `clients/macos/Resources/menu.pdf`：`lexora-mono-16.svg` 的黑色矢量版，作为输入法菜单模板图标。

改图标时先改 SVG，再重新生成上面这些文件，保持各尺寸缝隙不低于 1.5 像素。
