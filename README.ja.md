# RustOS v0.3 — Rust で書かれたベアメタル x86_64 OS (UEFI)

[English](README.md) | [한국어](README.ko.md) | [日本語](README.ja.md) | [简体中文](README.zh-CN.md) | [Español](README.es.md) | [Français](README.fr.md) | [Deutsch](README.de.md)

> **バイブコーディング**: RustOS はバイブコーディング (vibe coding) プロジェクトです — 自然言語で意図や要件を伝え、AI コーディングエージェントがコードの作成・テスト・反復改善を行う、会話型の AI 支援開発で作られています。

RustOS は **UEFI アプリケーション (`EFI/BOOT/BOOTX64.EFI`)** としてビルドされ、
OVMF や PC の UEFI ファームウェアから 32bpp リニアフレームバッファを引き継いだ後、
CPU・画面・タイマー・キーボード・マウス・ディスクをカーネルが直接制御します。
ディスプレイバックエンドは次の 3 種類から自動選択されます。

- **Bochs VBE DISPI** (QEMU `-vga std`, Bochs, VirtualBox): 実行時に任意の `WxH`
  モードを直接プログラムし、`ExitBootServices()` でブートサービスを終了します。
- **VMware SVGA II** (VMware Workstation/ESXi, 15ad:0405): PCI BAR0 の I/O レジスタで
  任意の `WxH` モードを設定し、BAR2 のコマンド FIFO に `SVGA_CMD_UPDATE` を入れて
  更新領域をホスト画面へ転送します。`ExitBootServices()` を呼ぶため、VMware UEFI GOP の
  固定モード制限を受けません。
- **UEFI GOP** (VM 以外の実 UEFI ハードウェア): ブートサービスを維持したまま実行時に
  ファームウェアの `GOP->SetMode()` を呼び、ファームウェアが提供するモードを切り替えます。

```
UEFI (OVMF/実ファームウェア) -> EFI/BOOT/BOOTX64.EFI (`#[entry] fn main` in src/main.rs)
   ├─ COM1 シリアル + 2 MiB 静的ヒープの初期化
   ├─ ディスプレイバックエンド初期化 (1280x800 を優先)
   │    ├─ Bochs VBE あり: VBE モード設定後 ExitBootServices()
   │    ├─ VMware SVGA II あり: BAR0 レジスタ + BAR2 FIFO 設定後 ExitBootServices()
   │    └─ なし (実ハードウェア): GOP 32bpp モード選択、ウォッチドッグ解除、
   │         Boot Services 維持 + メモリマップのスナップショット
   ├─ GDT/TSS + IDT (例外ハンドラ、IST ダブルフォールトスタック)
   ├─ 8259 PIC リマップ (0x20..0x2F)、ローカル APIC 無効化
   ├─ PIT 100 Hz (IRQ0) + PS/2 キーボード (IRQ1) + PS/2 マウス / vmmouse (IRQ12)
   ├─ 独自フレームバッファ GUI デスクトップ (上部ステータスバー + ドラッグ可能なウィンドウ + 下部ドック)
   ├─ RTC (CMOS) クロック、CPUID プローブ、ATA PIO ドライバ
   ├─ RSFS (RustOS ファイルシステム) マウント — GPT パーティション自動検出、初回起動時に自動フォーマット
   └─ シリアル (COM1) + PS/2 キーボードシェル
```

## 機能

- **UEFI ブート**: `x86_64-unknown-uefi` ターゲットと `uefi` クレートで単一の
  `BOOTX64.EFI` にビルドされます。別のアセンブリブートローダーやリンカースクリプトは不要です。
- **GUI デスクトップ**: 1280x800 フレームバッファに直接描画する独自デスクトップです。
  実行中の解像度変更時にはウィンドウ・ドック・アプリのレイアウトを再計算し、小さい画面では
  アプリキャンバスを自動的に縮小します。角丸、柔らかな影、アプリごとのアクセントカラーを
  備えたモダンな "ミッドナイトグラス" ダークテーマを採用し、内蔵アプリと初回起動時の
  アカウント設定ウィザードも同じ配色の角丸カード/ボタン/入力欄/リストを共有します。
  - 上部ステータスバー: 角丸の RustOS ロゴ/バージョンタイル、ステータスドット付きの
    マウスモード pill (`vmmouse abs` / `PS/2 mouse`)、毎秒更新される CMOS RTC の
    リアルタイム UTC 時計 pill。
  - 共有ウィンドウ: 柔らかな影とアプリカラーのタイトルアイコン、ホバーで強調される
    角丸タイトルバーボタンを備えたミッドナイトグラスのウィンドウ、同時に 1 つのアクティブアプリ。
    タイトルバーをドラッグしてもアプリ状態とスクロールバックを保持し、`X` で閉じ、
    ドックのボタンで再表示できます。ドックのアクティブなボタンをもう一度押すとウィンドウが
    隠れ、ドックを案内するヒントカードが表示されます。タイトルバーのボタンで最小化または
    最大化/復元し、右下隅をドラッグしてサイズを変更できます。
  - 内蔵アプリ (ドックから切替):
    - `Terminal`: テキストコンソールビューポート (既定 72x32 文字) とシェル。マウスホイールまたは Page Up/Down で最大 512 行の履歴をスクロールできます。
      文字をドラッグして選択し、`Ctrl+Shift+C` で RustOS 内部クリップボードへコピー、`Ctrl+Shift+V` でシェルへ貼り付けます。
    - `Files`: RSFS グラフィカルファイルマネージャー。現在フォルダーのパス、フォルダー優先の
      一覧 (サイズ/日付)、`Up`/`Root`/`New Folder`/`Rename`/`Copy`/`Cut`/`Paste`/`Delete`/
      `Refresh` ボタンとページ移動を備えます。クリックで選択、ダブルクリック (または Enter) で
      フォルダーへ入り、矢印キーで移動、Backspace で親へ、`Ctrl+C`/`Ctrl+X`/`Ctrl+V`/`Ctrl+R`
      のショートカットに対応します。変更は即座に RSFS に反映され、シェルと同じファイルシステムを
      共有します。ファイルやフォルダーを別のフォルダーへドラッグして移動できます。
      ファイルはコピー/貼り付け、フォルダーはドラッグまたは `Cut`/`Paste` で移動します
      (削除できるのは空のフォルダーのみ)。
    - `Paint`: 760x420 キャンバスにマウスドラッグで描画。12 色パレット、S/M/L ブラシ、
      `Clear canvas`、`Save BMP...` ボタン。保存ダイアログでは現在フォルダーの表示・
      フォルダーへの移動/親・ルート移動・ページ移動・新規フォルダー作成・ファイル選択・
      ファイル名入力ができ、24 ビット BMP にエンコードして RSFS に保存します (拡張子なしなら
      `.BMP` を自動付加、保存中は `Saving...` 表示)。ダイアログは矢印キー/Enter/Ctrl+U/Esc に
      対応し、最後に保存したフォルダーを記憶します。アプリを切り替えても絵は保持されます。
    - `Clock`: アナログ時計 (時/分/秒針、目盛り)、大きなデジタル UTC 時刻、日付/曜日、
      秒プログレスバー。RTC を読み毎秒更新します。
    - `Monitor`: アップタイム/ティック/IRQ/パケット/ポインターモード/ヒープ/RAM/ビデオ/CPU
      の概要と、最近のマウス・キーボード IRQ 活動の棒グラフ。
    - `Snake`: 24x16 グリッドのスネークゲーム。矢印キー/WASD、`P` で一時停止、
      ゲームオーバー後は Space/Enter または `Restart` ボタン。スコア/ハイスコア/長さを表示。
  - 下部ドック: 浮遊感のある角丸ドックに `Terminal`, `Files`, `Paint`, `Clock`, `Monitor`,
    `Snake`, `Help`, `Clear`, `Reboot`, `Shutdown` ボタン、アプリ別のカラードット、
    ホバー/クリックのハイライト (アクティブなアプリのボタンは点灯) を備えます。コマンドボタン
    (`Help`/`Clear`/`Reboot`/`Shutdown`) はターミナルへ切り替えてシェルコマンドを実行し、
    ウィンドウが閉じていても再表示します。
  - アプリフレームはオフスクリーンバッファ (1080x500) に描画して一括ブリットし、
    ウィンドウドラッグは既存ピクセルをコピーするためちらつきません。VMware SVGA では
    変更ピクセルのバウンディングボックスのみを `SVGA_CMD_UPDATE` で送るため、4K/5K でも
    入力の反応を維持します。
- **RSFS ファイルシステム**: OS 独自のファイルシステム。
  - ディスクイメージの GPT に `RustOS RSFS` タイプのパーティション (32 MiB) を作成し、
    カーネルが GPT エントリをスキャンして見つけます。FAT32 ESP とは完全に別です。
  - オンディスク構造: スーパーブロック (`RSFS` マジック/バージョン/レイアウト) +
    ブロックチェーンテーブル (FAT 役) + 共有ディレクトリエントリテーブル
    (64 バイト × 512 エントリ) + データブロック。各エントリは名前/サイズ/更新時刻/先頭ブロック/
    チェーンに加え、フォルダーフラグ (`flags` bit 1) と親フォルダー ID (`parent`、ルートは 0) を
    保存し、階層フォルダーを表現します。既存 v1 パーティションのフラットエントリは
    `parent=0` の通常ファイルとして自然に互換し、バージョンは 1 のままです。空ファイル、
    複数ブロックにまたがる大きなファイル、ネストしたフォルダーに対応します。
  - ATA PIO LBA28 マルチセクター読み書き (`REP INSW/OUTSW`、最大 16 セクターのバッチ、
    IRQ 無効ポーリング) で動作し、ドライブキャッシュのフラッシュはファイル操作ごとに 1 回です。
  - ディレクトリエントリテーブル (32 KiB) と FAT をメモリにキャッシュするため、`ls`/`stat`/
    `cat` の参照ではディスクを読まず、ファイルの読み書き/コピーは連続ブロックをマルチセクターで
    転送します。フォーマット/マウント/FAT フラッシュも連続セクターをまとめ、`df` は使用ブロックを
    増分で追跡します。1 MiB 級の `DRAW.BMP` の保存・コピーも数十 ms 程度です。
  - 初回起動時にパーティションが空なら自動フォーマットし、以降はマウントしてファイルを
    保持します。`./build.sh` でイメージを作り直しても既存の RSFS パーティションは保持されます。
  - パスは `/` 区切りで、絶対 (`/a/b`)・相対 (`a/b`)、`.`/`..`、先頭/重複 `/` に対応し最大
    127 バイトです。各名前は最大 32 バイトで、空白/`/`/`\`/制御文字、`.`/`..` は拒否します。
  - シェルから `ls`, `cd`, `pwd`, `mkdir`, `rmdir`, `cat`, `save`, `append`, `rm`, `touch`,
    `cp`, `mv`, `stat`, `df`, `fsck`, `format` (`mkfs`) でファイル/フォルダーを操作でき、
    GUI の `Files` アプリや Paint の `Save BMP...` ダイアログからもフォルダー選択・作成・
    ファイル名指定ができます。`cp`/`mv` の宛先が既存フォルダーなら元の名前を保ってその中へ
    コピー/移動し、空フォルダーのみ `rmdir` 可能です (現在フォルダーとその祖先/子孫は
    削除・移動不可)。`save` で既存ファイルを上書きする際は `Overwrite? [y/N]` を確認します。
- **解像度変更**: シェルの `res WxH` (別名 `resolution`) で実行中に切り替えます。
  ウィンドウ/ドック/ターミナルのレイアウトと Paint キャンバス・アプリ状態を維持したまま
  再描画します。
  - `res` (引数なし): 現在の解像度、バックエンド、利用可能なモード一覧を表示。
  - **プリセット 34 種**: 640x480, 720x480, 720x576, 800x600, 832x624, 960x540,
    960x640, 1024x600, 1024x768, 1152x864, 1280x720, 1280x768, 1280x800, 1280x960,
    1280x1024, 1360x768, 1366x768, 1400x1050, 1440x900, 1600x900, 1600x1200,
    1680x1050, 1920x1080, 1920x1200, 1920x1440, 2048x1152, 2048x1536, 2560x1080,
    2560x1440, 2560x1600, 3440x1440, 3840x2160, 4096x2160, 5120x2880。
  - **カスタム解像度**: `res 1232x776` のように 640x480..8192x8192 の任意 `WxH`。
  - **Bochs VBE 経路**: `W` が 8 の倍数で、32bpp フレームバッファがビデオメモリ
    (実行スクリプトでは 64 MiB) に収まる必要があります。1366x768 のように幅が 8 の倍数でない
    モードは QEMU VBE が幅を 8 単位に切り詰めるため明確なエラーになります
    (`1360x768` または GOP 経路の `1366x768` を使用)。64 MiB で 5120x2880 まで対応。
  - **VMware SVGA 経路**: PCI 15ad:0405 (SVGA II) の BAR0 レガシー I/O レジスタで
    `SVGA_REG_ENABLE`, `SVGA_REG_WIDTH/HEIGHT`, `PITCHLOCK` を直接設定します。
    BAR2 FIFO を初期化し、32bpp リニアモードが 64 MiB VRAM と `svga.maxWidth`/`maxHeight` の
    範囲に収まれば、34 プリセットと任意の `WxH` (1366x768, 5120x2880 など) を即座に切り替え
    られます。VMware ホストは VRAM を継続スキャンしないため、描画後に変更領域の
    `SVGA_CMD_UPDATE` を FIFO へ入れ `SVGA_REG_SYNC` で転送します。FIFO が GMR ベースの
    SVGA3 系は無理に駆動せず UEFI GOP へフォールバックします。
  - **UEFI GOP 経路 (実ハードウェア)**: ファームウェアが公開する 32bpp RGBX/BGRX リニア
    モードのみ選択でき、`res` の一覧に実際に利用可能なモードが表示されます。Boot Services を
    維持するため `ExitBootServices` 後には不可能な実行時 `SetMode` が動作します。
    実行時呼び出しの間はファームウェアの元の GDTR/IDTR とセグメントセレクタを復元し、復帰後に
    カーネルの GDT/IDT/セグメントを戻します。ファームウェア `SetMode` が PIC/PIT/APIC を
    触る可能性があるため、呼び出し後にタイマー/IRQ を再設定します。
  - 小さい解像度 (640x480, 800x600 など) ではドックボタンと文字を 1x に縮小し、
    1280x800 より大きい解像度では `min(w / 1280, h / 800)` の比率でウィンドウ、上部バー、
    ドック、ビットマップフォント、カーソル、固定 1080x500 アプリキャンバスも比例拡大
    (マウス座標の逆変換およびドックに収まる整数フォント/カーソル倍率) するため、
    640x480 から 4K/5K まで Files/Paint/Clock/Monitor/Snake をそのまま操作できます。
  - 実ハードウェアなしで GOP 経路を検証するには `./build.sh --features force-gop` でビルドし、
    QEMU でも VBE をスキップして UEFI GOP 実行時切替経路を使います。
- **時計設定**: `date set YYYY-MM-DD HH:MM:SS` または `settime` で CMOS RTC を直接設定します
  (`HH:MM:SS` のみなら日付を維持)。`date`/`time` で現在の UTC を確認できます。OS の表示時刻
  (ステータスバー/Clock アプリ/`date`/RSFS タイムスタンプ) は `src/rtc.rs` の
  `CLOCK_OFFSET_SECS` だけハードウェア RTC より遅れて表示し、現在は `-60` 秒 (1 分遅れ) です。
  `date set` は表示時計基準で入力した時刻が見えるように RTC へ書き込みます。
- **独自コンソール**: UEFI GOP の 32bpp リニアフレームバッファ (RGBX/BGRX 自動対応) に
  ビットマップフォント (8x8, 2x スケール) を直接描画します。文字グリッドを保持するため
  ウィンドウ移動/非表示後もテキストをそのまま再描画します。スクロール、バックスペース、
  行折り返しに対応します。
- **マウス**: PS/2 マウス (IRQ12) の 3 バイトパケットデコーダ + QEMU `vmmouse` 絶対座標モード +
  フレームバッファ上に直接描くソフトウェア矢印カーソル (ピクセル保存/復元)。`vmmouse` が
  なければ PS/2 相対移動へ自動フォールバックし、どちらも同じ `mouse::BUTTONS` 状態で
  GUI クリック/ドラッグを処理します。
- **パフォーマンス最適化**: release ビルドは `opt-level=3` + fat LTO + `codegen-units=1`。
  フレームバッファグリフはスキャンラインバッファを行単位 (`rep movsd`/`rep stosd`) でコピーし、
  アプリキャンバスのテキストはラン単位で書き込み、縮小ブリットは固定小数点ステップで整数除算を
  排除しました。イベントループはマウス移動が待機中のときだけカーソルを再描画し、アイドル時に
  ホスト画面更新を発生させません。
- **独自割り込み**: GDT/TSS (ダブルフォールト IST)、IDT、全 x86 例外ハンドラ、スプリアス IRQ 処理。
- **タイマー**: PIT 100 Hz で `ticks` を増やし、`uptime` に起動後の時間を表示します。
- **キーボード**: PS/2 i8042 初期化 (IRQ1 + set2→set1 変換 + スキャン有効化)、US 配列、
  Shift/Caps Lock、Backspace、Ctrl+C (左右 Ctrl)、テンキー Enter/Slash。
- **シェル編集**: ↑/↓ コマンド履歴 (16 件、シリアル `ESC[A/B` を含む)、Tab コマンド補完。
- **2 つの入力経路**: PS/2 キーボードと COM1 シリアル。
- **ハードウェアプローブ**: `cpu` (CPUID)、`disk` (primary master ATA IDENTIFY)、
  `date` (CMOS RTC UTC)、`memmap` (UEFI メモリマップ詳細)。RTC は読み取り前後で
  更新進行フラグ (UIP) を確認し、連続する 2 回のスナップショットが一致した場合のみ採用するため、
  分/秒境界での一瞬の誤読を防ぎます。
- **ヒープアロケーター**: 2 MiB BSS ヒープ (`linked_list_allocator`)。
- **パニック画面**: パニックメッセージを画面とシリアルに出力して停止します。
- **電源制御**: `reboot` (ACPI 0xCF9 + 8042 リセット、トリプルフォールトフォールバック)、
  `shutdown` / `shutdown -now` (ACPI S5)。

## 必要条件

- Rust **nightly** (`abi_x86_interrupt` 機能を使用) + `x86_64-unknown-uefi` ターゲット
  (`rust-toolchain.toml` で自動選択)
- `qemu-system-x86_64` と `edk2-ovmf` (OVMF UEFI ファームウェア)、`python3`
  - Arch: `sudo pacman -S qemu-system-x86 edk2-ovmf python`

## ビルド

```sh
./build.sh            # dev ビルド (opt-level = 2 の既定最適化)
./build.sh --release  # release ビルド
# -> target/esp/EFI/BOOT/BOOTX64.EFI
# -> target/rustos-efi.img  (GPT + FAT32 ESP + RSFS パーティション、67 MiB)
```

### VMware バンドル / UEFI ブート ISO

```sh
./build.sh --release
./scripts/mkvmware.sh
# -> target/vmware/RustOS/RustOS.vmx   (VMware Workstation UEFI VM)
# -> target/vmware/RustOS/RustOS.vmdk  (IDE monolithicSparse ディスク)
# -> target/rustos.iso                (UEFI El Torito ブート ISO)
# -> target/vmware/RustOS/RustOS.iso   (ISO のコピー)
```

- `scripts/mkvmware.sh` は `target/rustos-efi.img` を `qemu-img` で `adapter_type=ide` の
  VMDK に変換し VMX を作成します。カーネルの ATA PIO ドライバが IDE ディスクを読むため、
  VMDK は必ず `ide0:0` に接続してください (SCSI に接続すると RSFS がマウントされません)。
- `scripts/mkefiiso.py` は `EFI/BOOT/BOOTX64.EFI` を含む 4 MiB FAT16 El Torito ブート
  イメージを作り、VMware バンドルの `mkisofs` (なければシステムの `mkisofs`/`genisoimage`/
  `xorriso`) で ISO を作成して El Torito プラットフォーム ID を EFI (`0xEF`) にパッチします。
  ISO には RSFS パーティションがないため、起動時に `[warn] RSFS: RSFS is not mounted` が
  出力されファイルコマンドは使えませんが、シェルと GUI デスクトップは正常に動作します。
- **VMware Workstation で使用**: `target/vmware/RustOS/RustOS.vmx` を開いて電源を入れます
  (`vmrun start target/vmware/RustOS/RustOS.vmx gui`)。ファームウェア UEFI、メモリ 512 MiB、
  ディスク IDE VMDK、VRAM 64 MiB、`svga.maxWidth=5120` / `svga.maxHeight=2880`、シリアル
  ログは VM フォルダーの `serial.log` に記録されます。VMware SVGA II ネイティブバックエンドで
  起動すれば `ExitBootServices` 後も 34 プリセットとカスタム `res WxH` がすべて動作します
  (1366x768, 3840x2160, 5120x2880 を含む)。テスト環境 (Workstation 26) で VNC/ホスト画面表示、
  モード切替後の全画面更新、vmmouse クリック・ドラッグ、Paint 保存ダイアログのフォルダー作成・
  移動・ファイル名指定、640x480 の縮小レイアウトまで確認しました。
- **ISO 単体起動**: VMware で新規 VM を作る際はファームウェアを UEFI、CD/DVD に
  `target/rustos.iso` (またはバンドルの `RustOS.iso`) を指定します。ディスクがないため
  RSFS 警告の後シェル/GUI に入ります。永続的なファイル保存が必要なら VMDK/VMX を使ってください。
- **ヘッドレス/VNC**: 既定の VMX では VNC が無効です。画面を VNC で見るには VMX に
  `RemoteDisplay.vnc.enabled = "TRUE"` と `RemoteDisplay.vnc.port = "5901"` を追加します。

## 実行

```sh
./run.sh       # headless: シリアルコンソールをターミナルに接続
./run-gui.sh   # GUI ウィンドウ (1280x800 デスクトップ、シリアルもターミナルへ)
```

`run.sh` / `run-gui.sh` はシステムの `OVMF_CODE` / `OVMF_VARS` を探し、
`target/rustos-efi.img` を `-machine pc` + `-vga std` + `-global VGA.vgamem_mb=64` で起動します
(64 MiB ビデオメモリで 5120x2880 まで対応)。`run-gui.sh` は X11/XWayland (`GDK_BACKEND=x11`)
で GTK ウィンドウを開き、vmmouse がホストポインターを絶対座標で渡すためポインターグラブなしで
動作します。`-display gtk,show-menubar=off,zoom-to-fit=off` と `GDK_SCALE=1`/`GDK_DPI_SCALE=1`
でメニューバーとホストスケーリングを無効にするため、ホスト画面に収まる解像度 (例: 1920x1080) は
GTK ウィンドウサイズとゲストフレームバッファが 1:1 ピクセルで一致します。ホストモニターより
大きい解像度はゲスト側では正常に切り替わりますが、ウィンドウの一部がホスト画面外に出ることが
あります。GUI でも PS/2 キーボードとシリアル入力は同じシェルに入ります。

## シェルコマンド

| コマンド | 説明 |
|---|---|
| `help` | コマンド一覧 |
| `clear` | 画面クリア |
| `echo TXT` | TXT を出力 |
| `info` | システム/CPU/フレームバッファ/マウス/割り込み情報 |
| `mem` | UEFI メモリマップ概要 |
| `memmap` | UEFI メモリマップ詳細 (base/pages/size/type) |
| `cpu` | CPUID ベンダー・ブランド・family/model・機能・ハイパーバイザー |
| `disk` | ATA IDENTIFY (primary master: モデル/シリアル/セクター/LBA48/DMA) |
| `date` | CMOS RTC の現在時刻 (UTC) |
| `date set YYYY-MM-DD HH:MM:SS` | CMOS RTC 時刻設定 (`HH:MM:SS` のみ可) |
| `settime YYYY-MM-DD HH:MM:SS` | 時計設定 (`date set` と同じ) |
| `time` | `date` の別名 |
| `res` | 現在の解像度と対応モードを表示 |
| `res WxH` | 実行中に解像度変更 (34 プリセットまたは 640x480..8192x8192 のカスタム) |
| `resolution WxH` | `res` の別名 |
| `ls [PATH]` | RSFS フォルダー一覧 (既定: 現在フォルダー、フォルダーは `<DIR>`/`/` 表示) |
| `cd PATH` | 現在フォルダー変更 (`.`/`..`/絶対・相対パス) |
| `pwd` | 現在フォルダーの絶対パスを表示 |
| `mkdir [-p] PATH` | フォルダー作成 (`-p` は存在しない親も作成) |
| `rmdir PATH` | 空のフォルダーを削除 (現在フォルダー・祖先・子孫は拒否) |
| `cat PATH` | RSFS ファイルの内容を出力 |
| `save PATH TEXT...` | RSFS にテキストファイルを作成 (既存ファイルは上書き確認) |
| `append PATH TEXT...` | RSFS ファイル末尾にテキスト追加 |
| `rm PATH` | RSFS ファイル削除 (フォルダーは `rmdir`) |
| `touch PATH` | 空ファイル作成 (既にあれば維持) |
| `cp SRC DST` | RSFS ファイルコピー (DST がフォルダーなら中へ、ファイルなら上書き) |
| `mv SRC DST` | RSFS ファイル/フォルダーの名前変更・移動 (DST がフォルダーなら中へ移動) |
| `stat PATH` | RSFS 項目の種類/サイズ/ブロック数/先頭ブロック/時刻 |
| `df` | RSFS 使用量/ファイル・フォルダー数 |
| `fsck` | RSFS 整合性検査 (チェーン/サイズ/リーク/交差リンク/フォルダー親) |
| `format` | RSFS フォーマット (全ファイル削除) |
| `mkfs` | `format` の別名 |
| `ticks` | 起動後のタイマーティック |
| `uptime` | 起動後の経過時間 |
| `sleep N` | PIT ティック基準で N 秒待機 (0..60, `hlt` で待機) |
| `history` | コマンド履歴一覧 |
| `reboot` | 再起動 (ACPI/8042 リセット、トリプルフォールトフォールバック) |
| `shutdown` / `shutdown -now` | ACPI S5 で電源オフ |
| `halt` | CPU 停止 |
| `crash` | カーネルパニックを発生 (デモ) |

シェルでは次の GNU coreutils 互換コマンドも利用できます。既存のシェルコマンドと名前が
重なる `cat`, `cp`, `date`, `df`, `echo`, `ls`, `mkdir`, `mv`, `pwd`, `rm`, `rmdir`,
`sleep`, `stat`, `touch`, `uptime` は coreutils 実装で実行されます。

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

GNU coreutils 互換コマンドは `src/coreutils/` 配下の `no_std` Rust カーネル組み込み機能として提供されます。互換範囲はコマンドやオプションによって異なり、プロセス制御、シンボリックリンク、デバイスノード、SELinux コンテキストなど現在のベアメタル環境にない機能は利用できません。

RSFS が空の状態で初回起動すると root パスワードと最初のユーザーを設定します。ソルト付きパスワードハッシュはモード `0600` の `/etc/passwd` に保存されます。起動後は最初に作成した一般ユーザーのセッションです。`sudo COMMAND` は root パスワードを確認してコマンドを root 権限で1回実行し、認証成功後は同じユーザーに対して15分間認証を記憶します。`sudo su root` は root セッションに切り替え、直接の `su root` は拒否されます。`sudo useradd [-m] [-u UID] [-g GID] NAME` でユーザーを追加でき、新規アカウントは `sudo passwd NAME` でパスワードを設定するまでロックされます。ユーザー別の設定は `/config/<ユーザー名>`（ディレクトリ `0700`、ファイル `0600`）に保存され、解像度（`res`）、UI 倍率（`scale`、`scale [auto|50..400|0.5..4.0]`）、シェル履歴（`history`）、ターミナル内部クリップボード（`clipboard`）が起動時と `su` 切り替え時に自動で読み込まれます。RSFS はファイルの所有者/グループ/その他の読み書き権限とディレクトリの検索権限を適用し、root はチェックを回避します。これはカーネル内のアカウント文脈であり、プロセス分離ではないため、カーネルコードや物理ディスクに対するセキュリティ境界ではありません。

`grep` は基本正規表現 (`.`, `*`, `^`, `$`) と `-i`, `-v`, `-n`, `-c`, `-l`, `-F`, `-x`,
`-w` などの一般的なオプションに対応します。`tr` はバイト範囲、変換、削除、重複圧縮に対応し、
`tee` はパイプ入力を RSFS ファイルへ書けます。`join` はキーフィールドで 2 ファイルを結合し、
`split` はチャンクを RSFS に書き、`dd` は `if=`, `of=`, `bs=`, `count=`, `skip=` に対応します。

コマンド出力はパイプで次のコマンドへ渡せます: `cat notes.txt | sort | uniq` や
`echo hello world | wc`。ファイル引数を指定しないテキストコマンドはパイプ入力を読みます。
シェルは RSFS のリダイレクトにも対応します: `ls -l > out.txt`, `echo more >> out.txt`,
`wc -l < out.txt` (パイプと併用も可能: `cat a.txt | sort > sorted.txt`)。
引用符内の `|`, `<`, `>` は通常の文字として扱われます。

## レイアウト

```
Cargo.toml            # 依存: uefi, x86_64, spin, linked_list_allocator, font8x8
rust-toolchain.toml   # nightly + x86_64-unknown-uefi
.cargo/config.toml    # 既定ターゲット (x86_64-unknown-uefi)
src/main.rs           # UEFI エントリーポイント、ディスプレイバックエンド選択、メモリマップ、kprint/パニック
src/display.rs        # 解像度プリセット/パーサー、VBE・SVGA・GOP バックエンド選択と実行時切替 API
src/svga.rs           # VMware SVGA II PCI レジスタ/FIFO ドライバー、SVGA_CMD_UPDATE プレゼンテーション
src/gop.rs            # UEFI GOP 実行時 SetMode (Boot Services 維持、ファームウェアテーブル/セグメント切替)
src/fb.rs             # フレームバッファテキストコンソール (文字グリッド、RGBX/BGRX) + GUI 描画/縮小ブリット + カーソル
src/gui.rs            # デスクトップ (ステータスバー/共有ウィンドウ/ドック)、アプリ切替・クリック・ドラッグ・ホバーイベントループ
src/apps.rs           # 内蔵アプリ: Paint, Clock, System Monitor, Snake + 共通描画ヘルパー
src/files_app.rs      # 内蔵 Files アプリ: RSFS フォルダー参照・名前変更・コピー/移動/削除
src/canvas.rs         # オフスクリーンキャンバス描画プリミティブ (線/円/テキスト/ブリット)
src/interrupts.rs     # GDT/TSS/IDT、PIC/PIT/PS2 キーボード+マウス、例外/IRQ ハンドラ、ファームウェア呼び出し後の IRQ 再設定
src/keyboard.rs       # スキャンコード set 1 -> ASCII、リングバッファ
src/mouse.rs          # PS/2 マウス 3 バイトパケットデコーダ -> カーソル移動
src/vmmouse.rs        # QEMU vmmouse 絶対座標ポインタードライバー (sysv64 ABI)
src/rtc.rs            # CMOS RTC 読み書き (UIP 確認 + 連続スナップショット検証、BCD/12・24 時間)
src/vbe.rs            # Bochs VBE DISPI 任意解像度実行時切替 (VRAM/アラインメント検証、失敗時復元)
src/cpu.rs            # CPUID プローブ (ベンダー/ブランド/機能/ハイパーバイザー)
src/ata.rs            # ATA PIO IDENTIFY プローブ + LBA28 マルチセクター PIO (REP IN/OUTSW)/キャッシュフラッシュ
src/rsfs.rs           # RSFS ファイルシステム (GPT 探索/フォーマット/マウント、FAT/ディレクトリキャッシュ、パス/フォルダー、バッチ I/O、読み書き/削除/df)
src/serial.rs         # COM1 16550 (インライン asm in/out)、ポーリング入力
src/shell.rs          # ラインエディタ (Shell::feed) + コマンド実行 (履歴/Tab、パイプ/リダイレクト、GUI ボタン submit、RSFS コマンド)
src/coreutils/mod.rs  # GNU coreutils 互換内蔵ディスパッチ (date/echo/printf/seq/expr/...)
src/coreutils/fs.rs   # ファイル/ディスクコマンド (ls/cp/mv/rm/mkdir/stat/df/du/touch/truncate/...)
src/coreutils/text.rs # テキストコマンド (cat/head/tail/wc/sort/uniq/cut/paste/grep/tr/od/...)
src/coreutils/hash.rs # ハッシュ/エンコードコマンド (md5sum/sha1sum/sha256sum/cksum/base32/base64)
src/coreutils/hashes.rs # extended hashes/encodings (sha224/384/512sum, b2sum, sum, basenc)
src/coreutils/extra.rs # arch, chmod/chown/chgrp/chcon, install, kill, link/ln, mkfifo/mknod, nice, numfmt, pr/...
src/coreutils/more.rs  # csplit, fmt, pr, ptx, tsort
src/allocator.rs      # 2 MiB 静的ヒープ
scripts/mkimg.py      # GPT + FAT32 ESP + RSFS パーティションイメージ生成 (外部ツール不要)
scripts/mkvmware.sh   # VMware 用 VMDK + VMX + ブート ISO バンドル生成
scripts/mkefiiso.py   # FAT16 El Torito EFI ブート ISO 生成 (プラットフォーム ID パッチ)
build.sh / run.sh / run-gui.sh
```

## ライセンス

RustOS はフリーソフトウェアです。Free Software Foundation が発行する GNU General Public License のバージョン 3、または (任意で) それ以降のバージョンの条件に従って再配布および/または改変できます。

全文は [LICENSE](LICENSE) を参照してください (GPL-3.0-or-later)。GNU coreutils 互換コマンドは GNU coreutils (Copyright © Free Software Foundation, Inc.) の動作とアルゴリズムに基づく Rust 実装であり、同じライセンスで配布されます。
