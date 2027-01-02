# RustOS v0.3 — 用 Rust 编写的裸机 x86_64 操作系统 (UEFI)

[English](README.md) | [한국어](README.ko.md) | [日本語](README.ja.md) | [简体中文](README.zh-CN.md) | [Español](README.es.md) | [Français](README.fr.md) | [Deutsch](README.de.md)

> **Vibe coding（氛围编程）**：RustOS 是一个 vibe coding 项目——通过对话式 AI 辅助编程开发，用自然语言描述意图和需求，由 AI 编程代理编写、测试并迭代实现。

RustOS 以 **UEFI 应用程序 (`EFI/BOOT/BOOTX64.EFI`)** 的形式构建。OVMF/PC UEFI
固件执行它并移交 32bpp 线性帧缓冲，之后内核直接控制 CPU、显示、定时器、键盘、
鼠标和磁盘。显示后端会自动从三种方式中选择：

- **Bochs VBE DISPI** (QEMU `-vga std`、Bochs、VirtualBox)：在运行时直接编程任意
  `WxH` 模式，并通过 `ExitBootServices()` 终止启动服务。
- **VMware SVGA II** (VMware Workstation/ESXi, 15ad:0405)：通过 PCI BAR0 I/O
  寄存器编程任意 `WxH` 模式，并在 BAR2 命令 FIFO 上使用 `SVGA_CMD_UPDATE` 将变化的
  帧缓冲区域推送到主机。调用 `ExitBootServices()`，因此不受 VMware UEFI GOP
  固定模式列表的限制。
- **UEFI GOP** (虚拟机之外的真实 UEFI 硬件)：保持启动服务存活，在运行时调用固件
  `GOP->SetMode()` 在固件提供的模式之间切换。

```
UEFI (OVMF / 真实固件) -> EFI/BOOT/BOOTX64.EFI (`#[entry] fn main` in src/main.rs)
   ├─ COM1 串口 + 2 MiB 静态堆初始化
   ├─ 显示后端初始化 (优先 1280x800)
   │    ├─ 存在 Bochs VBE：设置 VBE 模式后 ExitBootServices()
   │    ├─ 存在 VMware SVGA II：配置 BAR0 寄存器 + BAR2 FIFO 后 ExitBootServices()
   │    └─ 其他情况 (真实硬件)：选择 GOP 32bpp 模式、禁用看门狗、
   │         保留 Boot Services + 快照内存映射
   ├─ 自定义帧缓冲控制台 + GUI 桌面初始化 + 启动横幅
   ├─ 禁用本地 APIC、重映射 8259 PIC (0x20..0x2F)
   ├─ GDT/TSS + IDT (异常处理程序、IST 双重故障栈)
   ├─ PIT 100 Hz (IRQ0) + PS/2 键盘 (IRQ1) + PS/2 鼠标 / vmmouse (IRQ12)
   ├─ 只读探测存储，扫描 GPT 查找 RSFS 分区并挂载（不会自动格式化）
   ├─ 缺少 /etc/passwd 时运行首次启动账户设置向导 (root 密码 + 第一个用户)
   ├─ 激活第一个用户 (UID 1000、/home/<名称>)，没有账户时使用 root
   └─ GUI 事件循环 + PS/2 键盘 / 串口 (COM1) shell
```

## 功能

- **UEFI 启动**：使用 `x86_64-unknown-uefi` 目标和 `uefi` crate 构建为单个
  `BOOTX64.EFI` 镜像。不需要单独的汇编引导程序或链接脚本。
- **GUI 桌面**：默认直接在 1280x800 帧缓冲上绘制的自定义桌面 (运行时改变分辨率会
  重新计算窗口、任务栏和应用布局，小屏幕上应用画布会自动缩放)。采用现代「midnight
  glass」深色主题，带有圆角、柔和阴影和按应用区分的强调色；内置应用和首次启动的账户
  设置向导也共享同一套圆角卡片、按钮、输入框和列表配色。
  - 顶部状态栏：圆角 RustOS 标志/版本磁贴、带状态点的鼠标模式胶囊 (`vmmouse abs` /
    `PS/2 mouse`)，以及实时 CMOS RTC UTC 时钟胶囊 (每秒更新)。
  - 共享窗口装饰：带柔和阴影、应用色标题图标和悬停高亮圆角标题栏按钮的 midnight glass
    圆角窗口，同一时间只有一个活动应用。拖动标题栏移动窗口时保留应用状态和回滚文本；
    `X` 关闭窗口，并可通过任务栏上的 `Apps` 启动器重新打开。再次点击任务栏上当前活动的
    应用按钮会隐藏窗口，并显示指向 `Apps` 按钮的淡雅提示卡片。标题栏按钮可最小化或
    最大化/还原窗口，拖动右下角可调整大小。
    双击标题栏，或将标题栏向上拖动直到指针到达屏幕顶部，可切换全屏：隐藏顶部栏和任务栏，
    窗口铺满屏幕，标题栏仍然保留，可再次双击或点击最大化/还原按钮退出；退出全屏时恢复
    之前的普通或最大化位置与大小。
  - 内置应用 (从任务栏的 Apps 启动器打开或切换)：
    - `Terminal`：文本控制台视口 (默认 72x32 字符) 和 shell。使用鼠标滚轮或按 Page Up/Down 可滚动查看最多 512 行终端历史。
      拖动鼠标选择终端文本，按 `Ctrl+Shift+C` 复制到 RustOS 内部剪贴板，再按 `Ctrl+Shift+V` 粘贴到 shell。
    - `Files`：图形化 RSFS 文件管理器。显示当前文件夹路径、文件夹优先的列表
      (大小/日期)，以及 `Up`/`Root`/`New Folder`/`Rename`/`Copy`/`Cut`/`Paste`/
      `Delete`/`Refresh` 按钮和分页。单击选择，双击 (或 Enter) 进入文件夹，方向键
      导航，Backspace 返回上级，支持 `Ctrl+C`/`Ctrl+X`/`Ctrl+V`/`Ctrl+R` 快捷键。
      所有更改立即写入 RSFS 并与 shell 共享。可将文件或文件夹拖到另一个文件夹中移动；
      文件支持复制/粘贴，文件夹可通过拖动或 `Cut`/`Paste` 移动 (只有空文件夹才能删除)。
    - `Paint`：在 760x420 画布上按住鼠标拖动绘制。12 色调色板、S/M/L 画笔、
      `Clear canvas` 和 `Save BMP...` (保存对话框显示当前文件夹，支持进入/返回上级
      文件夹、跳到根目录、分页、创建文件夹、选择文件和输入文件名；图像编码为 24 位
      BMP 并保存到 RSFS，未提供扩展名时追加 `.BMP`，保存期间显示 `Saving...`)。
      对话框中方向键选择项目/浏览文件夹，Enter 打开/保存，`Ctrl+U` 清空输入，Esc
      关闭，并记住上次保存的文件夹。切换应用时绘图内容会保留。
    - `Clock`：模拟时钟 (时/分/秒针、刻度)、大号数字 UTC 时间、日期/星期和秒进度条。
      读取 RTC 并每秒刷新。
    - `Monitor`：运行时间/滴答/IRQ/数据包/指针模式/堆/RAM/显存/CPU 摘要，以及最近
      鼠标和键盘 IRQ 活动的柱状图。
    - `Snake`：24x16 网格贪吃蛇游戏。方向键/WASD 移动，`P` 暂停，游戏结束后按
      Space/Enter 或点击 `Restart` 按钮。显示分数、最高分和长度。
    - `Settings`：带四个侧边栏选项卡的控制中心。`Appearance` 实时切换壁纸预设
      (`Midnight`、`Aurora`、`Sunset`、`Graphite`)；`Display` 切换分辨率（含返回显示器/驱动
      首选模式的 `Auto` 按钮）与 UI 缩放 (`Auto`、`100%`、`125%`、`150%`、`200%`)，
      并显示检测到的 GPU、首选模式与 EDID 显示器信息；`Aliases` 列出、添加、删除和清空 shell
      别名 (在输入框中按 Enter 添加)；`About` 显示账户/会话信息并提供 `Open Terminal`、
      `Reset wallpaper`、`Reset scale`、`Reboot` 和 `Shutdown` 操作。更改保存在
      `/config/<user>` 中并立即生效。
  - 底部任务栏：悬浮圆角任务栏，仅显示两个动态按钮——`Apps` 启动器按钮，以及窗口可见时的
    活动应用按钮（带应用强调色圆点、悬停/点击高亮和活动状态点亮）。点击 `Apps` 会打开
    “Applications”面板，其中包含七个应用（`Terminal`、`Files`、`Paint`、`Clock`、`Monitor`、
    `Snake`、`Settings`）的网格和 `SYSTEM` 行（`Help`、`Clear`、`Reboot`、`Shutdown`）；
    按 `Esc` 或点击外部可关闭。系统命令会切换到终端并运行 shell 命令，即使窗口已关闭也会
    重新打开。任务栏固定在屏幕底部，无论 UI 缩放如何都保持至少 100% 缩放和 16px 标签，
    因此在 `scale 50` 等较低缩放下仍清晰可见、可点击。
  - 应用帧渲染到离屏 1080x500 缓冲区后一次性位块传输；拖动时复制现有像素，因此更新
    不会闪烁。在 VMware SVGA 上仅通过 `SVGA_CMD_UPDATE` 发送变化像素的包围盒，即使在
    4K/5K 下也能保持输入响应。
- **RSFS 文件系统**：操作系统自己的文件系统。
  - 开发用磁盘镜像的 GPT 中包含 `RustOS RSFS` 分区 (32 MiB)；内核扫描每个可用
    块设备的 GPT 条目来找到它。它与 FAT32 ESP 完全独立。
  - 磁盘布局：超级块 (`RSFS` 魔数/版本/布局) + 块链表格 (FAT 角色) + 共享目录项表
    (512 个 64 字节条目) + 数据块。每个条目存储名称/大小/修改时间/首数据块 (块链保存在
    FAT 表中)，加上标志 (`flags` 位于第 40 字节：bit 0 已使用，bit 1 文件夹)、父文件夹 ID
    (`parent` 位于第 52 字节，根为 0)、权限 (`mode` 位于第 49 字节) 以及所有者/组 ID
    (`uid` 位于第 56 字节，`gid` 位于第 60 字节)，均存放在原格式预留的字节中。现有 v1
    分区的扁平条目自然保持兼容，作为采用默认权限 (文件夹 `0755`、文件 `0644`) 的
    `parent=0` 普通文件，版本仍为 1。支持空文件、跨多个块的大文件以及嵌套文件夹。
  - 每个条目携带 Unix 风格权限位和所有者/组 ID (`chmod`、`chown`、`chgrp`)。新文件默认
    `0644`，新文件夹默认 `0755`，归创建用户所有；根目录为 `0755`、`root:root` (0:0)。
    读写以及文件夹搜索/列表/创建检查使用所有者/组/其他位，root 可绕过这些检查。只有
    所有者或 root 可以 `chmod`，只有 root 可以更改所有权。`ls -l` 和 `stat` 显示存储的
    权限和 ID。`format`/`mkfs` 需要 root。
  - 存储层：`src/block.rs` 向 RSFS 提供 512 字节逻辑扇区，后端包括 UEFI Block I/O
    (固件暴露的 NVMe、SATA/AHCI 和 USB 大容量存储)、旧式 primary-master ATA PIO
    (LBA28 多扇区 `REP INSW/OUTSW`，用于 QEMU/IDE 及退出 Boot Services 的路径)，以及
    针对固件未暴露为可用 Block I/O 的控制器提供的轮询式原生 PCIe NVMe 回退
    (`src/nvme.rs`)。通过 512 字节适配器支持 512B/2Kn/4Kn 逻辑块设备；4Kn 介质的子块
    更新使用读-改-写，RSFS v1 磁盘布局保持不变。检测并报告只读介质、可移动介质更换、
    写缓存刷新和 I/O 错误。UEFI Block I/O 会保持 Boot Services 存活，绝不在
    `ExitBootServices()` 后调用；原生 ATA 与原生 NVMe 回退在退出 Boot Services 的路径上
    仍可使用。原生 NVMe 驱动每个控制器支持一个活动命名空间和一个轮询 I/O 队列，使用
    4 KiB 控制器页大小和 8 KiB DMA 传输窗口，不支持 MSI/MSI-X、IOMMU 映射或热移除/
    复位恢复；如果上游桥有可用内存窗口，运行时添加的控制器可由 `storage rescan` 发现。
    已可通过固件 Block I/O 使用的控制器仍交由固件管理。未实现原生
    AHCI/SCSI/USB 控制器驱动，因此这些设备仍依赖固件的 UEFI Block I/O。作为测试辅助，
    可使用 `./build.sh --features force-native-nvme` 构建以运行原生回退。Boot Services
    仍处于活动状态时，USB 输入通过同步轮询 `EFI_USB_IO_PROTOCOL` 支持固件暴露的 HID
    boot 键盘和鼠标。此路径仍属实验性，具体行为取决于固件的 USB 控制器和 HID 协议实现。
  - 在内存中缓存目录项表 (32 KiB) 和 FAT，因此 `ls`/`stat`/`cat` 查询不访问磁盘；
    文件读/写/复制以多扇区批次传输连续块。格式化/挂载/FAT 刷新也批量处理连续扇区，
    `df` 增量跟踪已用块。保存/复制 1 MiB 的 `DRAW.BMP` 只需几十毫秒。
  - 启动时以只读方式探测存储，扫描各设备的 GPT，并优先挂载启动磁盘上的有效 RSFS
    卷（否则挂载其他有效 RSFS 卷）。QEMU 开发镜像生成器 (`scripts/mkimg.py`) 会显式
    准备空的 RSFS 分区；空白或无法识别的物理卷保持不动，首次使用前必须由 root 显式
    执行 `format`/`mkfs`。用 `./build.sh` 重建镜像会保留现有 RSFS 分区。
  - 路径使用 `/`，支持绝对 (`/a/b`) 和相对 (`a/b`)、`.`/`..`、前导/重复 `/`，最长
    127 字节。每个名称最多 32 字节；空格、`/`、`\`、控制字符以及 `.`/`..` 名称会被
    拒绝。
  - 在 shell 中可用 `ls`、`cd`、`pwd`、`mkdir`、`rmdir`、`cat`、`save`、`append`、
    `rm`、`touch`、`cp`、`mv`、`stat`、`df`、`fsck` 和 `format` (`mkfs`) 管理文件/
    文件夹，也可使用 GUI `Files` 应用浏览、创建文件夹、重命名、复制/移动和删除，或使用
    Paint 的 `Save BMP...` 对话框选择/创建文件夹并按指定名称保存。如果 `cp`/`mv`
    目标是现有文件夹，则保留原名称复制/移动进去；只有空文件夹才能 `rmdir` (根目录、
    当前文件夹及其祖先受保护，`mv` 拒绝把文件夹移入自身或后代)。用 `save` 覆盖现有
    文件时会先询问 `Overwrite? [y/N]`。
- **分辨率切换**：在 shell 中通过 `res WxH` (别名 `resolution`) 运行时切换，同时保留
  应用状态，重新绘制窗口/任务栏/终端布局，并缩放 Paint 画布和应用视图。
  - **启动时自动匹配分辨率**：启动时以只读方式识别 PCI 显示控制器，并对所有 UEFI GOP
    句柄评分（优先支持 EDID 时序、具备 EDID 元数据、主控制台输出、可用 32bpp 模式及更大
    面积），从 `EdidActive`/`EdidDiscovered` 解析原生分辨率、厂商 ID、产品代码与显示器
    名称；若无可用 EDID 则沿用固件当前 GOP 模式，仅当两者均不适用时回退到 `1280x800`
    （Bochs VBE 下宽度向下对齐为 8 的倍数）。`/config/<user>/res` 中的手动设置仍会生效。
  - `res` (无参数)：显示当前分辨率、后端、自动/手动状态、首选模式、PCI GPU 厂商/ID 与
    GOP 句柄数、EDID 显示器信息和可用模式。
  - `res auto` (`res reset`)：清除手动保存的分辨率并切回显示器/驱动首选模式。
  - **34 种预设**：640x480, 720x480, 720x576, 800x600, 832x624, 960x540, 960x640,
    1024x600, 1024x768, 1152x864, 1280x720, 1280x768, 1280x800, 1280x960, 1280x1024,
    1360x768, 1366x768, 1400x1050, 1440x900, 1600x900, 1600x1200, 1680x1050,
    1920x1080, 1920x1200, 1920x1440, 2048x1152, 2048x1536, 2560x1080, 2560x1440,
    2560x1600, 3440x1440, 3840x2160, 4096x2160, 5120x2880。
  - **自定义分辨率**：640x480..8192x8192 范围内的任意 `WxH`，例如 `res 1232x776`。
  - **Bochs VBE 路径**：`W` 必须是 8 的倍数，32bpp 帧缓冲必须能放入显存 (运行脚本中
    为 64 MiB)；宽度不是 8 的倍数的 1366x768 等模式会产生明确的错误，因为 QEMU VBE
    会将宽度截断到 8 的倍数 (请改用 `1360x768` 或 GOP 的 `1366x768`)。64 MiB 支持
    最高 5120x2880。
  - **VMware SVGA 路径**：直接编程 PCI 15ad:0405 (SVGA II) 的 BAR0 传统 I/O 寄存器
    `SVGA_REG_ENABLE`、`SVGA_REG_WIDTH/HEIGHT` 和 `PITCHLOCK`。初始化 BAR2 FIFO 后，
    任何能放入 64 MiB VRAM 且满足 `svga.maxWidth`/`maxHeight` 限制的 32bpp 线性模式都
    可立即切换，包括全部 34 种预设和 1366x768 或 5120x2880 这样的任意 `WxH`。由于
    VMware 主机不会持续扫描 VRAM，绘制帧缓冲后会排队变化区域的 `SVGA_CMD_UPDATE`
    命令并通过 `SVGA_REG_SYNC` 提交。FIFO 基于 GMR 的 SVGA3 变体不会被强制使用，而是
    回退到 UEFI GOP。
  - **UEFI GOP 路径 (真实硬件)**：只能选择固件公布的 32bpp RGBX/BGRX 线性模式；`res`
    会列出实际可用的模式。由于保持 Boot Services 存活，运行时 `SetMode` 可以工作，
    而在 `ExitBootServices` 之后这是不可能的。运行时调用前后会恢复固件原来的
    GDTR/IDTR 和段选择子，之后恢复内核的 GDT/IDT/段。由于固件 `SetMode` 可能干扰
    PIC/PIT/APIC，调用后会重新配置定时器/IRQ。
  - 在小分辨率 (640x480、800x600 等) 下字形会缩小；在大于 1280x800 的分辨率下，窗口、
    顶部栏、任务栏、位图字体、光标以及固定的 1080x500 应用画布会按最低 100% 的
    `min(w / 1280, h / 800)` 比例放大（反向映射鼠标坐标，并按任务栏宽度限制整数字体/光标
    倍率），因此从 640x480 到 4K/5K 都能保持一致比例使用 Files/Paint/Clock/Monitor/Snake。
    任务栏本身不会缩小到 100% 以下，并使用至少 16px 的标签，因此降低 UI 缩放（包括
    `scale 50`）不会让它移出屏幕或变得难以点击；Applications 面板也会缩小以适应较小屏幕。
  - **UI 缩放命令**：`scale` 显示当前生效的缩放 (自动或手动)、分辨率以及字体/光标倍率；
    `scale 150`、`scale 1.5` 或 `scale 200%` 在 50–400% (0.5–4.0) 范围内设置手动缩放，
    `scale auto` (`scale reset`) 恢复自动缩放。设置按用户保存在 `/config/<user>/scale`，
    在启动时以及 `su` 后重新加载。
  - 若要在没有真实硬件的情况下验证 GOP 路径，使用 `./build.sh --features force-gop`
    构建；即使在 QEMU 中也会跳过 VBE 并使用 UEFI GOP 运行时模式切换。
- **时钟设置**：使用 `date set YYYY-MM-DD HH:MM:SS` 或 `settime` 直接设置 CMOS RTC
  (`HH:MM:SS` 单独使用会保留日期)；用 `date`/`time` 检查当前 UTC。操作系统显示时钟
  (状态栏/Clock 应用/`date`/RSFS 时间戳) 通过 `src/rtc.rs` 中的 `CLOCK_OFFSET_SECS`
  比硬件 RTC 慢，当前为 `-60` 秒 (慢一分钟)。`date set` 写入 RTC，使输入的时间在
  显示 (偏移) 时钟下出现。
- **自定义控制台**：直接在 UEFI GOP 32bpp 线性帧缓冲中绘制位图字体 (8x8，2x 缩放，
  自动处理 RGBX/BGRX)。保留字符网格，因此窗口移动/隐藏后文本仍能干净重绘。支持滚动、
  退格和自动换行。
- **鼠标**：PS/2 鼠标 (IRQ12) 3 字节数据包解码器 + QEMU `vmmouse` 绝对坐标模式 +
  直接在帧缓冲上绘制的软件箭头光标 (像素保存/恢复)。当 `vmmouse` 不存在时自动回退到
  PS/2 相对移动；两条路径都通过相同的 `mouse::BUTTONS` 状态驱动 GUI 点击/拖动。
- **性能优化**：release 构建使用 `opt-level=3` + fat LTO + `codegen-units=1`。帧缓冲
  字形逐行复制扫描线缓冲区 (`rep movsd`/`rep stosd`)，应用画布文本按连续段写入，
  缩放位块传输使用定点步进以消除整数除法。事件循环仅在有待处理鼠标移动时重绘光标，
  因此空闲状态不会产生主机显示更新。
- **自有中断**：GDT/TSS (双重故障 IST)、IDT、所有 x86 异常处理程序以及伪 IRQ 处理。
- **定时器**：PIT 100 Hz 递增 `ticks`；`uptime` 显示启动以来经过的时间。
- **键盘**：PS/2 i8042 初始化 (IRQ1 + set2→set1 转换 + 启用扫描)、US 布局、
  Shift/Caps Lock、Backspace、Ctrl+C (左右 Ctrl) 以及小键盘 Enter/Slash。
- **Shell 编辑**：↑/↓ 命令历史 (16 条，包括串口 `ESC[A/B`)、Tab 命令补全。
- **Shell 别名**：用 `alias 名称=命令` (或 `alias 名称 命令`) 定义持久别名，用
  `alias [NAME]` 列出/查看，用 `unalias NAME...` 或 `unalias -a` 删除。别名在命令位置
  (行首以及 `;`/`|` 之后) 展开，支持带循环保护的链式别名、保留后续参数并参与 Tab 补全。
  别名按用户保存在 `/config/<user>/aliases`，启动时和 `su` 后加载。
- **两种输入路径**：PS/2 键盘和 COM1 串口。
- **硬件探测**：`cpu` (CPUID)、`disk`/`storage [list|rescan|select N]` (块设备、
  后端/总线、扇区大小、容量、启动/数据角色、跳过原因、RSFS 选择)、`date` (CMOS RTC UTC)、
  `memmap` (详细 UEFI 内存映射)。RTC 在读取前后检查更新进行中 (UIP) 标志，并且只接受
  连续两次一致的快照，避免在分钟/秒边界的一次性错误读取。
- **堆分配器**：2 MiB BSS 堆 (`linked_list_allocator`)。
- **恐慌屏幕**：将恐慌消息打印到屏幕和串口，然后停止。
- **电源控制**：`reboot` (ACPI 0xCF9 + 8042 复位，三重故障回退)、
  `shutdown` / `shutdown -now` (ACPI S5)。

## 依赖

- Rust **nightly** (使用 `abi_x86_interrupt`) + `x86_64-unknown-uefi` 目标
  (由 `rust-toolchain.toml` 自动选择)
- `qemu-system-x86_64` 和 `edk2-ovmf` (OVMF UEFI 固件)、`python3`
  - Arch：`sudo pacman -S qemu-system-x86 edk2-ovmf python`

## 构建

```sh
./build.sh            # 开发构建 (默认优化 opt-level = 2)
./build.sh --release  # 发布构建
# -> target/esp/EFI/BOOT/BOOTX64.EFI
# -> target/rustos-efi.img  (GPT + FAT32 ESP + RSFS 分区，67 MiB)
```

存储测试 (QEMU/OVMF 矩阵)：`python3 scripts/test_storage.py [TEST ...]`
— `python3 scripts/test_storage.py --list` 可列出测试用例。
`native_nvme_512`、`native_nvme_4kn` 和 `native_nvme_hotplug` 用例会使用
`--features force-native-nvme` 构建单独的 debug EFI（或使用
`RUSTOS_NATIVE_NVME_EFI`），并验证 `ExitBootServices()` 之后的原生回退路径以及
`storage rescan` 的热插拔发现。

### VMware 包 / UEFI 启动 ISO

```sh
./build.sh --release
./scripts/mkvmware.sh
# -> target/vmware/RustOS/RustOS.vmx   (VMware Workstation UEFI 虚拟机)
# -> target/vmware/RustOS/RustOS.vmdk  (IDE monolithicSparse 磁盘)
# -> target/rustos.iso                (UEFI El Torito 启动 ISO)
# -> target/vmware/RustOS/RustOS.iso   (ISO 副本)
```

- `scripts/mkvmware.sh` 使用 `qemu-img` 将 `target/rustos-efi.img` 转换为
  `adapter_type=ide` 的 VMDK 并写入 VMX。此包将 VMDK 附加到 `ide0:0`，因为该路径使用
  旧式 ATA PIO 后端，不依赖固件 Block I/O 或保持 Boot Services 存活。根据虚拟控制器
  和固件版本，VMware 固件也可能通过 UEFI Block I/O 暴露 SATA、NVMe 或 SCSI 磁盘，
  但该路径取决于固件，且未在此包中验证；如果未检测到磁盘，请检查 `disk`/`storage`
  并附加到 `ide0:0`。针对固件未暴露控制器的原生 NVMe 回退已存在，但 VMware NVMe
  尚未验证，原生 AHCI/SCSI 驱动尚未实现。
- `scripts/mkefiiso.py` 构建包含 `EFI/BOOT/BOOTX64.EFI` 的 4 MiB FAT16 El Torito
  启动镜像，并通过 VMware 自带的 `mkisofs` (或系统的 `mkisofs`/`genisoimage`/`xorriso`)
  创建 ISO，然后将 El Torito 平台 ID 修补为 EFI (`0xEF`)。ISO 没有 RSFS 分区，
  因此启动时会打印 `[warn] RSFS: RSFS is not mounted`，文件命令不可用，但 shell 和
  GUI 桌面仍正常工作。
- **使用 VMware Workstation**：打开 `target/vmware/RustOS/RustOS.vmx` 并开机
  (`vmrun start target/vmware/RustOS/RustOS.vmx gui`)。固件为 UEFI，内存 512 MiB，
  磁盘为 IDE VMDK，VRAM 64 MiB，`svga.maxWidth=5120` / `svga.maxHeight=2880`；
  串口日志写入虚拟机文件夹中的 `serial.log`。使用原生 VMware SVGA II 后端启动时，
  即使在 `ExitBootServices` 之后也支持全部 34 种预设和自定义 `res WxH` (包括
  1366x768、3840x2160 和 5120x2880)。在测试环境 (Workstation 26) 中已验证
  VNC/主机显示、模式切换后的全帧刷新、vmmouse 点击/拖动、Paint 保存对话框的文件夹
  创建/导航/文件名输入，以及 640x480 缩放布局。
- **仅从 ISO 启动**：在 VMware 中创建新虚拟机时，将固件设置为 UEFI，并将
  `target/rustos.iso` (或包中的 `RustOS.iso`) 附加到 CD/DVD。没有单独的磁盘，
  RSFS 会发出警告，shell/GUI 启动但没有持久文件存储；使用 VMDK/VMX 以获得持久文件。
- **无头/VNC**：默认 VMX 中禁用了 VNC。要通过 VNC 查看屏幕，请向 VMX 添加
  `RemoteDisplay.vnc.enabled = "TRUE"` 和 `RemoteDisplay.vnc.port = "5901"`。

## 运行

```sh
./run.sh       # 无头：串口控制台连接到终端
./run-gui.sh   # GUI 窗口 (1280x800 桌面，串口也连接到终端)
```

`run.sh` / `run-gui.sh` 会查找系统的 `OVMF_CODE` / `OVMF_VARS`，并使用
`-machine pc` + `-vga std` + `-global VGA.vgamem_mb=64` 启动
`target/rustos-efi.img` (64 MiB 显存支持最高 5120x2880)。`run-gui.sh` 在
X11/XWayland (`GDK_BACKEND=x11`) 上打开 GTK 窗口；vmmouse 以绝对坐标传递主机指针，
因此不需要捕获指针。`-display gtk,show-menubar=off,zoom-to-fit=off` 和
`GDK_SCALE=1`/`GDK_DPI_SCALE=1` 禁用菜单栏和主机缩放，因此适合主机显示器的分辨率
(例如 1920x1080) 与 GTK 窗口大小及客户机帧缓冲逐像素 1:1 匹配。大于主机显示器的
分辨率在客户机中仍能正确切换，但窗口的一部分可能超出屏幕。在 GUI 模式下，PS/2 键盘
和串口输入都进入同一个 shell。

## Shell 命令

| 命令 | 描述 |
|---|---|
| `help [TOPIC]` | 按组显示命令帮助 (`all`、`shell`、`files`、`text`、`system`、`users` 或 `COMMAND`；另支持 `pipes`、`redirect`、`terminal` 主题) |
| `clear` | 清屏 |
| `echo TXT` | 输出 TXT (支持 `-n`、`-e`、`-E`) |
| `info` | 系统/CPU/帧缓冲/鼠标/中断信息 |
| `mem` | UEFI 内存映射摘要 |
| `memmap` | 详细 UEFI 内存映射 (基址/页数/大小/类型) |
| `cpu` | CPUID 厂商/品牌/family/model/特性/虚拟机监控器 |
| `disk` | 显示块设备诊断信息（后端/总线、型号、容量、块大小、角色、跳过/RSFS 状态） |
| `storage [list\|rescan\|select N]` | 显示存储报告、可移动介质更换后重新扫描，或选择设备 N |
| `date` | 当前 CMOS RTC 时间 (UTC) |
| `date set YYYY-MM-DD HH:MM:SS` | 设置 CMOS RTC 时间 (允许只用 `HH:MM:SS`) |
| `settime YYYY-MM-DD HH:MM:SS` | 设置时钟 (与 `date set` 相同) |
| `time` | `date` 的别名 |
| `res` | 显示当前分辨率、自动/手动状态、首选模式和支持的模式 |
| `res auto` | 跟随显示器/驱动首选模式（清除 `/config/<user>/res`；别名 `res reset`） |
| `res WxH` | 运行时切换分辨率 (34 种预设或自定义 640x480..8192x8192) |
| `resolution WxH` | `res` 的别名 |
| `scale [PCT\|auto\|reset]` | 显示或覆盖 UI 缩放 (`auto`/`reset`、`50..400`、`0.5..4.0` 或 `150%`；保存在 `/config/<user>/scale`) |
| `alias [NAME[=VALUE]]` | 列出别名、显示 `NAME` 或定义/替换持久别名 (也接受 `alias NAME VALUE`；保存在 `/config/<user>/aliases`，最多 64 个) |
| `unalias NAME...` | 删除一个或多个别名 (`-a` 清空全部；保存在 `/config/<user>/aliases`) |
| `ls [OPTION...] [PATH...]` | 列出 RSFS 文件夹 (默认当前文件夹；`-l` 显示权限/所有者/组/大小/日期，另支持 `-a`、`-h`、`-R`、`-F` 等) |
| `cd PATH` | 更改当前文件夹 (`.`/`..`/绝对/相对路径) |
| `pwd` | 输出当前文件夹的绝对路径 |
| `mkdir [-p] PATH...` | 创建文件夹 (`-p` 同时创建缺失的父文件夹；允许指定多个路径) |
| `rmdir PATH...` | 删除空文件夹 (`-p` 同时删除父文件夹；拒绝根目录、当前文件夹和祖先) |
| `cat [PATH...]` | 输出 RSFS 文件内容 (没有文件参数时读取管道/重定向输入) |
| `save PATH TEXT...` | 在 RSFS 中创建文本文件 (覆盖前询问) |
| `append PATH TEXT...` | 向 RSFS 文件追加文本 |
| `rm PATH...` | 删除 RSFS 文件 (`-r` 递归删除文件夹并保护根目录/当前文件夹/祖先；`-f` 忽略不存在的文件) |
| `touch PATH...` | 不存在时创建空文件；现有文件更新时间 (`-c` 跳过创建) |
| `cp [OPTION...] SRC... DST` | 复制 RSFS 文件 (`-r`/`-R`/`-a` 复制文件夹，`-p` 保留权限/所有者，`-n` 禁止覆盖；DST 为文件夹则复制进去，为文件则覆盖) |
| `mv [OPTION...] SRC... DST` | 重命名/移动 RSFS 文件或文件夹 (`-n`、`-v`；DST 为文件夹则移动进去；文件夹不能移入自身/后代) |
| `stat [OPTION...] PATH...` | 显示 RSFS 条目元数据 (类型/大小/块数/权限/所有者/组/修改时间；`-c FORMAT` 自定义输出) |
| `df` | 显示 RSFS 使用量 (默认 1K 块；`-h`、`-m`；挂载于 `/`) |
| `fsck` | RSFS 完整性检查 (链/大小/泄漏/交叉链接/文件夹父级) |
| `format` | 格式化 RSFS (仅 root；删除所有文件) |
| `mkfs` | `format` 的别名 (仅 root) |
| `ticks` | 启动以来的定时器滴答数 |
| `uptime` | 启动以来的时间 |
| `sleep N...` | 基于 PIT 滴答等待 (支持 `s`/`m`/`h`/`d` 后缀和小数，总计最多 60 秒，使用 `hlt` 空闲) |
| `history` | 显示命令历史 (16 条；↑/↓ 调出) |
| `sudo COMMAND...` | 验证 root 密码后以 root 权限执行一条命令 (按 UID 缓存 15 分钟；`sudo su root` 保持 root 会话) |
| `su [USER]` | 切换账户 (切换到其他非 root 账户需要目标密码；非 root 直接执行 `su root` 会被拒绝；重新加载 `/config`) |
| `useradd [-m] [-u UID] [-g GID] NAME` | 添加锁定账户 (仅 root；`-m` 创建 `/home/NAME`) |
| `passwd [USER]` | 修改自己的密码 (root 可修改任意账户；非 root 需先验证当前密码) |
| `id [USER]` / `whoami` / `groups [USER]` | 显示账户 ID、用户名或组 |
| `reboot` | 重启 (ACPI/8042 复位，三重故障回退) |
| `shutdown` / `shutdown -now` | 通过 ACPI S5 关机 |
| `halt` | 停止 CPU |
| `crash` | 触发内核恐慌 (演示) |

Shell 还提供 GNU coreutils 兼容命令。与现有 shell 命令同名的 —
`cat`、`cp`、`date`、`df`、`echo`、`ls`、`mkdir`、`mv`、`pwd`、`rm`、`rmdir`、
`sleep`、`stat`、`time`、`touch`、`uptime` — 会通过 coreutils 实现执行。

```text
`[`, `arch`, `b2sum`, `base32`, `base64`, `basename`, `basenc`, `cat`,
`chcon`, `chgrp`, `chmod`, `chown`, `chroot`, `cksum`, `cmp`, `comm`, `cp`,
`csplit`, `cut`, `date`, `dd`, `df`, `dir`, `dircolors`, `dirname`, `du`,
`echo`, `env`, `expand`, `expr`, `factor`, `false`, `fmt`, `fold`, `grep`,
`groups`, `head`, `hostid`, `hostname`, `id`, `install`, `join`, `kill`,
`link`, `ln`, `logname`, `ls`, `md5sum`, `mkdir`, `mkfifo`, `mknod`,
`mktemp`, `mv`, `nice`, `nl`, `nohup`, `nproc`, `numfmt`, `od`, `paste`,
`pathchk`, `passwd`, `pinky`, `pr`, `printenv`, `printf`, `ptx`, `pwd`, `readlink`,
`realpath`, `rm`, `rmdir`, `runcon`, `seq`, `sha1sum`, `sha224sum`,
`sha256sum`, `sha384sum`, `sha512sum`, `shred`, `shuf`, `sleep`, `sort`,
`split`, `stat`, `stdbuf`, `stty`, `sum`, `su`, `sudo`, `sync`, `tac`, `tail`, `tee`,
`test`, `time`, `timeout`, `touch`, `tr`, `true`, `truncate`, `tsort`,
`tty`, `uname`, `unexpand`, `uniq`, `unlink`, `uptime`, `useradd`, `users`, `vdir`,
`wc`, `who`, `whoami`, `yes`.
```

GNU coreutils 兼容命令以内置 `no_std` Rust 内核代码的形式位于 `src/coreutils/`。不同命令和选项的兼容程度不同；当前裸机环境不具备的进程控制、符号链接、设备节点和 SELinux 上下文功能不可用。

首次使用空白 RSFS 分区启动时，或缺少 `/etc/passwd` 时，首次启动向导会要求输入 root 密码及确认、用户名以及用户密码及确认（Tab/Enter 在字段间移动；密码以掩码显示且至少 4 个字符）。用户名由 1–24 个 ASCII 字母、数字、`_` 或 `-` 组成，必须以字母或数字开头，且不能为 `root`。账户和按账户加盐的密码哈希（SHA-256，1024 次迭代）保存在 `/etc/passwd`（权限 `0600`，所有者 `root:root`）。第一个用户以 UID/GID 1000 和 `/home/<名称>`（`0700`）创建，系统在该用户的会话和主目录中启动（若不存在 UID 1000 账户则回退到 root）。`sudo COMMAND [ARGS...]` 使用 root 密码验证后以 root 权限运行一条命令；验证成功后对该 UID 缓存 15 分钟。`sudo su root`（或 `sudo su`）进入持久 root 会话，而非 root 用户直接执行 `su root` 会被拒绝。`su [USER]` 切换账户，切换到其他非 root 账户时需要目标账户密码，并重新加载该用户的 `/config` 设置；root 无需密码即可切换。使用 `sudo useradd [-m] [-u UID] [-g GID] NAME` 添加账户（仅 root；UID/GID 从 1000 起自动分配，GID 默认为 UID，`-m` 创建权限 `0700` 的 `/home/NAME`）；新账户在使用 `sudo passwd NAME` 设置密码前处于锁定（`!`）状态。`passwd [USER]` 修改当前账户密码，root 可修改任意账户密码；非 root 用户修改已有密码时必须先输入当前密码，且密码至少 4 个字符。`id [USER]`、`whoami`、`groups [USER]`、`who`、`users` 和 `logname` 显示当前账户或查询本地账户。各用户的设置保存在 `/config/<用户名>`（`/config` 为 `0755` `root:root`，每个用户目录为该用户所有的 `0700`，文件为 `0600`），包括分辨率（`res`）、UI 缩放（`scale`，`scale [auto|50..400|0.5..4.0]`）、桌面壁纸预设（`wallpaper`）、shell 别名（`aliases`，每行一个 `name=command`）、shell 命令历史（`history`）和终端内部剪贴板（`clipboard`），在启动和 `su` 切换账户后加载，大部分也可在 `Settings` 应用中修改。RSFS 在每个条目中保存 Unix 风格权限位和所有者/组 ID（新文件 `0644`、新文件夹 `0755`，归创建者所有；根目录 `0755` `root:root`），对文件操作应用所有者/组/其他读写位以及文件夹搜索/列表/创建检查，并允许 root 绕过这些检查。所有者（或 root）可通过 `chmod` 修改权限，只有 root 可通过 `chown`/`chgrp` 更改所有权；`format`/`mkfs` 也需要 root。这是内核中的账户上下文，不提供进程隔离，也不能防范内核代码或直接读取磁盘的访问。

`grep` 支持基本正则表达式 (`.`, `*`, `^`, `$`) 和常见选项如 `-i`, `-v`, `-n`,
`-c`, `-l`, `-F`, `-x`, `-w`。`tr` 支持字节范围、转换、删除和压缩；`tee` 将管道
输入写入 RSFS 文件。`join` 按键字段合并两个文件，`split` 将分块写入 RSFS，`dd`
支持 `if=`、`of=`、`bs=`、`count=` 和 `skip=`。

命令输出可以通过管道传给下一条命令：`cat notes.txt | sort | uniq` 或
`echo hello world | wc`。没有文件操作数的文本命令读取管道输入。Shell 还支持 RSFS
重定向：`ls -l > out.txt`、`echo more >> out.txt`、`wc -l < out.txt` (也可与管道
一起使用：`cat a.txt | sort > sorted.txt`)。引号内的 `|`、`<` 和 `>` 被视为普通字符。

## 目录结构

```
Cargo.toml            # 依赖：uefi, x86_64, spin, linked_list_allocator, font8x8
rust-toolchain.toml   # nightly + x86_64-unknown-uefi
.cargo/config.toml    # 默认目标 (x86_64-unknown-uefi)
src/main.rs           # UEFI 入口点、启动顺序、显示后端选择、内存映射、首次启动向导、kprint/panic
src/display.rs        # 分辨率预设/解析器、VBE/SVGA/GOP 后端选择和运行时切换 API
src/svga.rs           # VMware SVGA II PCI 寄存器/FIFO 驱动、SVGA_CMD_UPDATE 呈现
src/gop.rs            # UEFI GOP 运行时 SetMode (保留 Boot Services，切换固件表/段)
src/fb.rs             # 帧缓冲文本控制台 (字符网格、RGBX/BGRX、回滚/选择) + GUI 绘制/缩放位块传输 + 光标、缩放覆盖、剪贴板
src/gui.rs            # 桌面 (状态栏/共享窗口/Apps 任务栏)、首次启动账户设置向导、应用切换、点击/拖动/悬停/调整大小/全屏事件循环
src/apps.rs           # 内置应用：Paint、Clock、System Monitor、Snake + 共享绘制辅助函数
src/settings_app.rs   # Settings 控制中心 (Appearance/Display/Aliases/About)、壁纸、分辨率、缩放、别名编辑
src/files_app.rs      # 内置 Files 应用：RSFS 文件夹浏览/重命名/复制/移动/删除
src/canvas.rs         # 离屏画布绘制原语 (线/圆/文本/位块传输)
src/interrupts.rs     # GDT/TSS/IDT、PIC/PIT/PS2 键盘+鼠标、异常/IRQ 处理、固件调用后 IRQ 重配
src/keyboard.rs       # 扫描码 set 1 -> ASCII、环形缓冲区
src/mouse.rs          # PS/2 鼠标 3 字节数据包解码器 -> 光标移动
src/vmmouse.rs        # QEMU vmmouse 绝对坐标指针驱动 (sysv64 ABI)
src/rtc.rs            # CMOS RTC 读取/设置 (UIP 检查 + 连续快照验证，BCD/12/24 小时)
src/vbe.rs            # Bochs VBE DISPI 任意分辨率运行时切换 (VRAM/对齐检查，失败时恢复)
src/cpu.rs            # CPUID 探测 (厂商/品牌/特性/虚拟机监控器)
src/block.rs          # 512 字节块层：UEFI Block I/O + ATA PIO + 原生 NVMe 后端、4Kn RMW 适配器、诊断
src/nvme.rs           # 原生 PCIe NVMe 回退 (轮询 admin/I/O 队列、identify、读/写/刷新)
src/ata.rs            # 旧式 primary-master ATA PIO 后端 (LBA28 多扇区 PIO、缓存刷新)
src/rsfs.rs           # RSFS 文件系统 (GPT 发现/只读探测/格式化/挂载、FAT/目录缓存、路径/文件夹、权限/所有者/组元数据、批量 I/O、读/写/删除/df/fsck)
src/config.rs         # 按用户的 /config/<user> 设置 (res/scale/wallpaper/aliases/history/clipboard，0700/0600，su 后重新加载)
src/users.rs          # 账户、首次启动设置、加盐密码哈希、当前 UID/GID、useradd/passwd/su 辅助函数
src/serial.rs         # COM1 16550 (内联 asm in/out)、轮询输入
src/shell.rs          # 行编辑器 (Shell::feed) + 命令执行 (历史/Tab、管道/重定向、分组帮助、GUI 按钮提交、scale/RSFS/账户命令)
src/coreutils/mod.rs  # GNU coreutils 兼容内建分发 (date/echo/printf/seq/expr、id/groups/whoami、passwd/su/sudo/useradd、...)
src/coreutils/fs.rs   # 文件/磁盘命令 (ls/cp/mv/rm/mkdir/stat/df/du/touch/truncate/...)
src/coreutils/text.rs # 文本命令 (cat/head/tail/wc/sort/uniq/cut/paste/grep/tr/od/...)
src/coreutils/hash.rs # 哈希/编码命令 (md5sum/sha1sum/sha256sum/cksum/base32/base64)
src/coreutils/hashes.rs # extended hashes/encodings (sha224/384/512sum, b2sum, sum, basenc)
src/coreutils/extra.rs # arch, chmod/chown/chgrp/chcon, install, kill, link/ln, mkfifo/mknod, nice, numfmt, ...
src/coreutils/more.rs  # csplit, fmt, pr, ptx, tsort
src/allocator.rs      # 2 MiB 静态堆
scripts/mkimg.py      # GPT + FAT32 ESP + 显式空白 RSFS 分区镜像生成器 (无需外部工具)
scripts/test_storage.py # QEMU/OVMF 存储测试矩阵 (ATA/UEFI NVMe/AHCI/USB、原生 NVMe、512B/4Kn、错误、Boot Services)
scripts/mkvmware.sh   # 生成 VMware VMDK + VMX + 启动 ISO 包
scripts/mkefiiso.py   # FAT16 El Torito EFI 启动 ISO 生成器 (修补平台 ID)
build.sh / run.sh / run-gui.sh
```

## 许可证

RustOS 是自由软件：你可以依据自由软件基金会发布的 GNU 通用公共许可证第 3 版或 (由你选择) 任何更高版本的条款重新分发和/或修改它。

完整文本见 [LICENSE](LICENSE) (GPL-3.0-or-later)。GNU coreutils 兼容命令是基于 GNU coreutils (Copyright © Free Software Foundation, Inc.) 的行为和算法用 Rust 实现的，并以相同许可证分发。
