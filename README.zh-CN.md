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
   ├─ GDT/TSS + IDT (异常处理程序、IST 双重故障栈)
   ├─ 重映射 8259 PIC (0x20..0x2F)、禁用本地 APIC
   ├─ PIT 100 Hz (IRQ0) + PS/2 键盘 (IRQ1) + PS/2 鼠标 / vmmouse (IRQ12)
   ├─ 自定义帧缓冲 GUI 桌面 (顶部状态栏 + 可拖动窗口 + 底部程序坞)
   ├─ RTC (CMOS) 时钟、CPUID 探测、ATA PIO 驱动
   ├─ 挂载 RSFS (RustOS File System) — 自动发现 GPT 分区，首次启动时格式化
   └─ 串口 (COM1) + PS/2 键盘 shell
```

## 功能

- **UEFI 启动**：使用 `x86_64-unknown-uefi` 目标和 `uefi` crate 构建为单个
  `BOOTX64.EFI` 镜像。不需要单独的汇编引导程序或链接脚本。
- **GUI 桌面**：默认直接在 1280x800 帧缓冲上绘制的自定义桌面 (运行时改变分辨率会
  重新计算窗口、程序坞和应用布局，小屏幕上应用画布会自动缩放)。采用现代「midnight
  glass」深色主题，带有圆角、柔和阴影和按应用区分的强调色；内置应用和首次启动的账户
  设置向导也共享同一套圆角卡片、按钮、输入框和列表配色。
  - 顶部状态栏：圆角 RustOS 标志/版本磁贴、带状态点的鼠标模式胶囊 (`vmmouse abs` /
    `PS/2 mouse`)，以及实时 CMOS RTC UTC 时钟胶囊 (每秒更新)。
  - 共享窗口装饰：带柔和阴影、应用色标题图标和悬停高亮圆角标题栏按钮的 midnight glass
    圆角窗口，同一时间只有一个活动应用。拖动标题栏移动窗口时保留应用状态和回滚文本；
    `X` 关闭窗口，程序坞按钮可重新打开。再次点击当前活动的程序坞按钮会隐藏窗口，并显示
    指向程序坞的淡雅提示卡片。标题栏按钮可最小化或最大化/还原窗口，拖动右下角可调整大小。
  - 内置应用 (点击程序坞按钮切换)：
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
  - 底部程序坞：悬浮圆角程序坞，包含 `Terminal`、`Files`、`Paint`、`Clock`、`Monitor`、
    `Snake`、`Help`、`Clear`、`Reboot`、`Shutdown` 按钮、按应用区分颜色的圆点以及悬停/点击
    高亮 (活动应用按钮保持点亮)。命令按钮 (`Help`/`Clear`/`Reboot`/`Shutdown`) 会切换到
    终端并运行 shell 命令；即使窗口已关闭也会重新打开。
  - 应用帧渲染到离屏 1080x500 缓冲区后一次性位块传输；拖动时复制现有像素，因此更新
    不会闪烁。在 VMware SVGA 上仅通过 `SVGA_CMD_UPDATE` 发送变化像素的包围盒，即使在
    4K/5K 下也能保持输入响应。
- **RSFS 文件系统**：操作系统自己的文件系统。
  - 在磁盘镜像的 GPT 中创建 `RustOS RSFS` 分区 (32 MiB)；内核扫描 GPT 条目找到它。
    它与 FAT32 ESP 完全独立。
  - 磁盘布局：超级块 (`RSFS` 魔数/版本/布局) + 块链表格 (FAT 角色) + 共享目录项表
    (512 个 64 字节条目) + 数据块。每个条目存储名称/大小/修改时间/首块/链，以及
    文件夹标志 (`flags` 第 1 位) 和父文件夹 ID (`parent`，根为 0) 来表示层级文件夹。
    现有 v1 分区的扁平条目自然保持兼容，作为 `parent=0` 的普通文件，版本仍为 1。
    支持空文件、跨多个块的大文件以及嵌套文件夹。
  - 使用 ATA PIO LBA28 多扇区读写 (`REP INSW/OUTSW`，最多 16 扇区一批，关闭 IRQ
    轮询)，每次文件操作刷新一次驱动器缓存。
  - 在内存中缓存目录项表 (32 KiB) 和 FAT，因此 `ls`/`stat`/`cat` 查询不访问磁盘；
    文件读/写/复制以多扇区批次传输连续块。格式化/挂载/FAT 刷新也批量处理连续扇区，
    `df` 增量跟踪已用块。保存/复制 1 MiB 的 `DRAW.BMP` 只需几十毫秒。
  - 首次启动时自动格式化空分区，之后启动时挂载以保留文件。用 `./build.sh` 重建镜像
    会保留现有 RSFS 分区。
  - 路径使用 `/`，支持绝对 (`/a/b`) 和相对 (`a/b`)、`.`/`..`、前导/重复 `/`，最长
    127 字节。每个名称最多 32 字节；空格、`/`、`\`、控制字符以及 `.`/`..` 名称会被
    拒绝。
  - 在 shell 中可用 `ls`、`cd`、`pwd`、`mkdir`、`rmdir`、`cat`、`save`、`append`、
    `rm`、`touch`、`cp`、`mv`、`stat`、`df`、`fsck` 和 `format` (`mkfs`) 管理文件/
    文件夹，也可使用 GUI `Files` 应用浏览、创建文件夹、重命名、复制/移动和删除，或使用
    Paint 的 `Save BMP...` 对话框选择/创建文件夹并按指定名称保存。如果 `cp`/`mv`
    目标是现有文件夹，则保留原名称复制/移动进去；只有空文件夹才能 `rmdir` (当前文件夹
    及其祖先/后代不能删除或移动)。用 `save` 覆盖现有文件时会先询问 `Overwrite? [y/N]`。
- **分辨率切换**：在 shell 中通过 `res WxH` (别名 `resolution`) 运行时切换，同时保留
  应用状态，重新绘制窗口/程序坞/终端布局，并缩放 Paint 画布和应用视图。
  - `res` (无参数)：显示当前分辨率、后端和可用模式。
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
  - 在小分辨率 (640x480、800x600 等) 下，程序坞按钮和字形按 1x 缩小；在大于 1280x800
    的分辨率下，窗口、顶部栏、程序坞、位图字体、光标以及固定的 1080x500 应用画布会按
    `min(w / 1280, h / 800)` 比例放大 (反向映射鼠标坐标，并按程序坞宽度限制整数
    字体/光标倍率)，因此从 640x480 到 4K/5K 都能保持一致比例使用 Files/Paint/Clock/
    Monitor/Snake。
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
- **两种输入路径**：PS/2 键盘和 COM1 串口。
- **硬件探测**：`cpu` (CPUID)、`disk` (主盘 ATA IDENTIFY)、`date` (CMOS RTC UTC)、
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
  `adapter_type=ide` 的 VMDK 并写入 VMX。由于内核通过 ATA PIO 驱动读取 IDE 磁盘，
  VMDK 必须附加到 `ide0:0`；附加到 SCSI 控制器会导致 RSFS 无法挂载。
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
| `help` | 列出命令 |
| `clear` | 清屏 |
| `echo TXT` | 输出 TXT |
| `info` | 系统/CPU/帧缓冲/鼠标/中断信息 |
| `mem` | UEFI 内存映射摘要 |
| `memmap` | 详细 UEFI 内存映射 (基址/页数/大小/类型) |
| `cpu` | CPUID 厂商/品牌/family/model/特性/虚拟机监控器 |
| `disk` | ATA IDENTIFY (主盘：型号/序列号/扇区/LBA48/DMA) |
| `date` | 当前 CMOS RTC 时间 (UTC) |
| `date set YYYY-MM-DD HH:MM:SS` | 设置 CMOS RTC 时间 (允许只用 `HH:MM:SS`) |
| `settime YYYY-MM-DD HH:MM:SS` | 设置时钟 (与 `date set` 相同) |
| `time` | `date` 的别名 |
| `res` | 显示当前分辨率和支持的模式 |
| `res WxH` | 运行时切换分辨率 (34 种预设或自定义 640x480..8192x8192) |
| `resolution WxH` | `res` 的别名 |
| `ls [PATH]` | 列出 RSFS 文件夹 (默认当前文件夹；文件夹显示为 `<DIR>`/`/`) |
| `cd PATH` | 更改当前文件夹 (`.`/`..`/绝对/相对路径) |
| `pwd` | 输出当前文件夹的绝对路径 |
| `mkdir [-p] PATH` | 创建文件夹 (`-p` 同时创建缺失的父文件夹) |
| `rmdir PATH` | 删除空文件夹 (拒绝当前文件夹、祖先、后代) |
| `cat PATH` | 输出 RSFS 文件内容 |
| `save PATH TEXT...` | 在 RSFS 中创建文本文件 (覆盖前询问) |
| `append PATH TEXT...` | 向 RSFS 文件追加文本 |
| `rm PATH` | 删除 RSFS 文件 (文件夹请用 `rmdir`) |
| `touch PATH` | 如果不存在则创建空文件 (保留现有文件) |
| `cp SRC DST` | 复制 RSFS 文件 (DST 为文件夹则复制进去；为文件则覆盖) |
| `mv SRC DST` | 重命名/移动 RSFS 文件或文件夹 (DST 为文件夹则移动进去) |
| `stat PATH` | 显示 RSFS 条目的类型/大小/块数/首块/时间 |
| `df` | RSFS 使用量/文件和文件夹数量 |
| `fsck` | RSFS 完整性检查 (链/大小/泄漏/交叉链接/文件夹父级) |
| `format` | 格式化 RSFS (删除所有文件) |
| `mkfs` | `format` 的别名 |
| `ticks` | 启动以来的定时器滴答数 |
| `uptime` | 启动以来的时间 |
| `sleep N` | 基于 PIT 滴答等待 N 秒 (0..60，使用 `hlt` 空闲) |
| `history` | 显示命令历史 |
| `reboot` | 重启 (ACPI/8042 复位，三重故障回退) |
| `shutdown` / `shutdown -now` | 通过 ACPI S5 关机 |
| `halt` | 停止 CPU |
| `crash` | 触发内核恐慌 (演示) |

Shell 还提供 GNU coreutils 兼容命令。与现有 shell 命令同名的 —
`cat`、`cp`、`date`、`df`、`echo`、`ls`、`mkdir`、`mv`、`pwd`、`rm`、`rmdir`、
`sleep`、`stat`、`touch`、`uptime` — 会通过 coreutils 实现执行。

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

首次使用空白 RSFS 分区启动时会设置 root 密码并创建第一个用户。账户和加盐密码哈希保存在权限为 `0600` 的 `/etc/passwd`。系统以首个创建的普通用户启动。`sudo COMMAND` 验证 root 密码后以 root 权限运行一条命令；验证成功后为该用户缓存 15 分钟。`sudo su root` 可进入持久 root 会话，直接执行 `su root` 会被拒绝。使用 `sudo useradd [-m] [-u UID] [-g GID] NAME` 添加账户；新账户在使用 `sudo passwd NAME` 设置密码前处于锁定状态。各用户的设置保存在 `/config/<用户名>`（目录权限 `0700`，文件权限 `0600`），包括分辨率（`res`）、UI 缩放（`scale`，`scale [auto|50..400|0.5..4.0]`）、shell 命令历史（`history`）和终端内部剪贴板（`clipboard`），在启动和 `su` 切换账户时自动加载。RSFS 会对文件读写和目录搜索应用所有者/组/其他权限，root 可绕过检查。这是内核中的账户上下文，不提供进程隔离，也不能防范内核代码或直接读取磁盘的访问。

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
src/main.rs           # UEFI 入口点、显示后端选择、内存映射、kprint/panic
src/display.rs        # 分辨率预设/解析器、VBE/SVGA/GOP 后端选择和运行时切换 API
src/svga.rs           # VMware SVGA II PCI 寄存器/FIFO 驱动、SVGA_CMD_UPDATE 呈现
src/gop.rs            # UEFI GOP 运行时 SetMode (保留 Boot Services，切换固件表/段)
src/fb.rs             # 帧缓冲文本控制台 (字符网格、RGBX/BGRX) + GUI 绘制/缩放位块传输 + 光标
src/gui.rs            # 桌面 (状态栏/共享窗口/程序坞)、应用切换、点击/拖动/悬停事件循环
src/apps.rs           # 内置应用：Paint、Clock、System Monitor、Snake + 共享绘制辅助函数
src/files_app.rs      # 内置 Files 应用：RSFS 文件夹浏览/重命名/复制/移动/删除
src/canvas.rs         # 离屏画布绘制原语 (线/圆/文本/位块传输)
src/interrupts.rs     # GDT/TSS/IDT、PIC/PIT/PS2 键盘+鼠标、异常/IRQ 处理、固件调用后 IRQ 重配
src/keyboard.rs       # 扫描码 set 1 -> ASCII、环形缓冲区
src/mouse.rs          # PS/2 鼠标 3 字节数据包解码器 -> 光标移动
src/vmmouse.rs        # QEMU vmmouse 绝对坐标指针驱动 (sysv64 ABI)
src/rtc.rs            # CMOS RTC 读取/设置 (UIP 检查 + 连续快照验证，BCD/12/24 小时)
src/vbe.rs            # Bochs VBE DISPI 任意分辨率运行时切换 (VRAM/对齐检查，失败时恢复)
src/cpu.rs            # CPUID 探测 (厂商/品牌/特性/虚拟机监控器)
src/ata.rs            # ATA PIO IDENTIFY 探测 + LBA28 多扇区 PIO (REP IN/OUTSW)/缓存刷新
src/rsfs.rs           # RSFS 文件系统 (GPT 发现/格式化/挂载、FAT/目录缓存、路径/文件夹、批量 I/O、读/写/删除/df)
src/serial.rs         # COM1 16550 (内联 asm in/out)、轮询输入
src/shell.rs          # 行编辑器 (Shell::feed) + 命令执行 (历史/Tab、管道/重定向、GUI 按钮提交、RSFS 命令)
src/coreutils/mod.rs  # GNU coreutils 兼容内建分发 (date/echo/printf/seq/expr/...)
src/coreutils/fs.rs   # 文件/磁盘命令 (ls/cp/mv/rm/mkdir/stat/df/du/touch/truncate/...)
src/coreutils/text.rs # 文本命令 (cat/head/tail/wc/sort/uniq/cut/paste/grep/tr/od/...)
src/coreutils/hash.rs # 哈希/编码命令 (md5sum/sha1sum/sha256sum/cksum/base32/base64)
src/coreutils/hashes.rs # extended hashes/encodings (sha224/384/512sum, b2sum, sum, basenc)
src/coreutils/extra.rs # arch, chmod/chown/chgrp/chcon, install, kill, link/ln, mkfifo/mknod, nice, numfmt, ...
src/coreutils/more.rs  # csplit, fmt, pr, ptx, tsort
src/allocator.rs      # 2 MiB 静态堆
scripts/mkimg.py      # GPT + FAT32 ESP + RSFS 分区镜像生成器 (无需外部工具)
scripts/mkvmware.sh   # 生成 VMware VMDK + VMX + 启动 ISO 包
scripts/mkefiiso.py   # FAT16 El Torito EFI 启动 ISO 生成器 (修补平台 ID)
build.sh / run.sh / run-gui.sh
```

## 许可证

RustOS 是自由软件：你可以依据自由软件基金会发布的 GNU 通用公共许可证第 3 版或 (由你选择) 任何更高版本的条款重新分发和/或修改它。

完整文本见 [LICENSE](LICENSE) (GPL-3.0-or-later)。GNU coreutils 兼容命令是基于 GNU coreutils (Copyright © Free Software Foundation, Inc.) 的行为和算法用 Rust 实现的，并以相同许可证分发。
