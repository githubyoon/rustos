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
   ├─ 独自フレームバッファコンソール + GUI デスクトップ初期化 + 起動バナー
   ├─ ローカル APIC 無効化、8259 PIC リマップ (0x20..0x2F)
   ├─ GDT/TSS + IDT (例外ハンドラ、IST ダブルフォールトスタック)
   ├─ PIT 100 Hz (IRQ0) + PS/2 キーボード (IRQ1) + PS/2 マウス / vmmouse (IRQ12)
   ├─ ストレージを読み取り専用で調査し、GPT から RSFS パーティションを見つけてマウント (自動フォーマットなし)
   ├─ /etc/passwd がない場合は初回起動アカウント設定ウィザードを実行 (root パスワード + 最初のユーザー)
   ├─ 最初のユーザー (UID 1000、/home/<名前>) を有効化、アカウントがなければ root を使用
   └─ GUI イベントループ + PS/2 キーボード / シリアル (COM1) シェル
```

## 機能

- **UEFI ブート**: `x86_64-unknown-uefi` ターゲットと `uefi` クレートで単一の
  `BOOTX64.EFI` にビルドされます。別のアセンブリブートローダーやリンカースクリプトは不要です。
- **GUI デスクトップ**: 1280x800 フレームバッファに直接描画する独自デスクトップです。
  実行中の解像度変更時にはウィンドウ・タスクバー・アプリのレイアウトを再計算し、小さい画面では
  アプリキャンバスを自動的に縮小します。角丸、柔らかな影、アプリごとのアクセントカラーを
  備えたモダンな "ミッドナイトグラス" ダークテーマを採用し、内蔵アプリと初回起動時の
  アカウント設定ウィザードも同じ配色の角丸カード/ボタン/入力欄/リストを共有します。
  - 上部ステータスバー: 角丸の RustOS ロゴ/バージョンタイル、ステータスドット付きの
    マウスモード pill (`vmmouse abs` / `PS/2 mouse`)、毎秒更新される CMOS RTC の
    リアルタイム UTC 時計 pill。
  - 共有ウィンドウ: 柔らかな影とアプリカラーのタイトルアイコン、ホバーで強調される
    角丸タイトルバーボタンを備えたミッドナイトグラスのウィンドウ、同時に 1 つのアクティブアプリ。
    タイトルバーをドラッグしてもアプリ状態とスクロールバックを保持し、`X` で閉じ、
    タスクバーの `Apps` ランチャーから再表示できます。タスクバーのアクティブなアプリ
    ボタンをもう一度押すとウィンドウが隠れ、`Apps` ボタンを案内するヒントカードが
    表示されます。タイトルバーのボタンで最小化または
    最大化/復元し、右下隅をドラッグしてサイズを変更できます。タイトルバーをダブルクリックするか、
    上へドラッグしてポインターが画面上端に達するとフルスクリーンを切り替えます。フルスクリーンでは
    上部バーとタスクバーが隠れ、ウィンドウが画面全体を埋め、タイトルバーは残るのでダブルクリック
    または最大化/復元ボタンで解除できます。解除すると以前の通常/最大化の位置とサイズに戻ります。
  - 内蔵アプリ (タスクバーの Apps ランチャーから開く/切替):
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
    - `Settings`: 4 つのサイドバータブを備えたコントロールセンター。`Appearance` で
      ライブ壁紙プリセット (`Midnight`, `Aurora`, `Sunset`, `Graphite`)、`Display` で
      解像度 (モニター/ドライバーの推奨モードに戻す `Auto` ボタン付き) と UI 倍率
      (`Auto`, `100%`, `125%`, `150%`, `200%`)、検出した GPU/推奨モード/EDID モニター情報を表示し、
      別名の一覧/追加/削除/全削除 (入力欄で Enter 追加)、`About` でアカウント/セッション
      情報と `Open Terminal`, `Reset wallpaper`, `Reset scale`, `Reboot`, `Shutdown`
      操作を提供します。変更は `/config/<user>` に保存され即座に反映されます。
  - 下部タスクバー: 浮遊感のある角丸タスクバーで、動的ボタンを 2 つだけ表示します。
    `Apps` ランチャーボタンと、ウィンドウ表示中のアクティブアプリボタン (アプリ別の
    アクセントカラードット、ホバー/クリックのハイライト、アクティブ点灯) です。
    `Apps` を押すと 7 つのアプリ (`Terminal`, `Files`, `Paint`, `Clock`, `Monitor`,
    `Snake`, `Settings`) のグリッドと `SYSTEM` 行 (`Help`, `Clear`, `Reboot`,
    `Shutdown`) を備えた "Applications" パネルが開き、`Esc` または外側のクリックで
    閉じます。システムコマンドはターミナルへ切り替えてシェルコマンドを実行し、ウィンドウが
    閉じていても再表示します。タスクバーは画面下部に固定され、UI 倍率に関係なく最低
    100% の倍率と 16px のラベルを保つため、`scale 50` のような低い倍率でも読めて
    クリックできます。
  - アプリフレームはオフスクリーンバッファ (1080x500) に描画して一括ブリットし、
    ウィンドウドラッグは既存ピクセルをコピーするためちらつきません。VMware SVGA では
    変更ピクセルのバウンディングボックスのみを `SVGA_CMD_UPDATE` で送るため、4K/5K でも
    入力の反応を維持します。
- **RSFS ファイルシステム**: OS 独自のファイルシステム。
  - 開発用ディスクイメージの GPT に `RustOS RSFS` タイプのパーティション (32 MiB) があり、
    カーネルが使用可能な各ブロックデバイスの GPT エントリをスキャンして見つけます。
    FAT32 ESP とは完全に別です。
  - オンディスク構造: スーパーブロック (`RSFS` マジック/バージョン/レイアウト) +
    ブロックチェーンテーブル (FAT 役) + 共有ディレクトリエントリテーブル
    (64 バイト × 512 エントリ) + データブロック。各エントリは名前/サイズ/更新時刻/先頭データ
    ブロック (ブロックチェーンは FAT テーブルに格納) に加え、フラグ (`flags` 40 バイト目:
    bit 0 使用中、bit 1 フォルダー)、親フォルダー ID (`parent` 52 バイト目、ルートは 0)、
    モード (`mode` 49 バイト目)、所有者/グループ ID (`uid` 56 バイト目、`gid` 60 バイト目) を
    元の形式で予約されていたバイトに保存します。既存 v1 パーティションのフラットエントリは
    既定モード (フォルダー `0755`、ファイル `0644`) の `parent=0` 通常ファイルとして自然に
    互換し、バージョンは 1 のままです。空ファイル、複数ブロックにまたがる大きなファイル、
    ネストしたフォルダーに対応します。
  - 各エントリは Unix 風の権限ビットと所有者/グループ ID を保持します (`chmod`, `chown`,
    `chgrp`)。新規ファイルは `0644`、新規フォルダーは `0755` が既定で作成ユーザーが所有し、
    ルートディレクトリは `0755` の `root:root` (0:0) です。読み書きとディレクトリの検索/
    一覧/作成チェックは所有者/グループ/その他のビットに従い、root はこれを回避します。
    `chmod` は所有者または root のみ、所有権変更は root のみが実行できます。`ls -l` と
    `stat` は保存された権限と ID を表示します。`format`/`mkfs` は root のみ実行できます。
  - ストレージ層: `src/block.rs` が RSFS に 512 バイト論理セクターを提供します。バックエンドは
    UEFI Block I/O (ファームウェアが公開する NVMe、SATA/AHCI、USB マスストレージ)、
    レガシー primary-master ATA PIO (LBA28 マルチセクター `REP INSW/OUTSW`、QEMU/IDE および
    Boot Services を終了する経路用)、さらにファームウェアが使用可能な Block I/O として公開しない
    コントローラー向けのポーリング型ネイティブ PCIe NVMe フォールバック (`src/nvme.rs`) の
    3 つです。512 バイト/2Kn/4Kn 論理ブロックデバイスを 512 バイトアダプターで対応し、
    4Kn メディアの部分ブロック更新は読み取り-変更-書き込みを使い、RSFS v1 のオンディスク
    レイアウトは変えません。読み取り専用メディア、リムーバブルメディアの交換、書き込みキャッシュの
    フラッシュ、I/O エラーを検出して報告します。UEFI Block I/O は Boot Services を維持し、
    `ExitBootServices()` 後には決して呼びません。ネイティブ ATA とネイティブ NVMe フォールバックは
    Boot Services を終了する経路でも引き続き利用できます。ネイティブ NVMe ドライバーは
    コントローラーごとに 1 つのアクティブ名前空間と 1 つのポーリング I/O キュー、4 KiB の
    コントローラーページサイズ、8 KiB の DMA 転送ウィンドウに対応し、MSI/MSI-X、IOMMU マッピング、
    ホットリムーブ/リセット復旧には対応しません。実行時に追加されたコントローラーは、上流ブリッジに
    空きメモリウィンドウがあれば `storage rescan` で検出します。ファームウェア Block I/O で既に
    利用可能なコントローラーはファームウェアに任せます。ネイティブ AHCI/SCSI/USB
    コントローラードライバーは
    未実装のため、それらのデバイスは引き続きファームウェアの UEFI Block I/O に依存します。
    テスト用には `./build.sh --features force-native-nvme` でビルドしてネイティブフォールバックを
    実行できます。USB 入力は Boot Services が有効な間、ファームウェアが公開する HID ブート
    キーボードとマウスを `EFI_USB_IO_PROTOCOL` の同期ポーリングでサポートします。この経路は
    実験的で、USB コントローラーと HID プロトコルのファームウェア実装に依存します。
  - ディレクトリエントリテーブル (32 KiB) と FAT をメモリにキャッシュするため、`ls`/`stat`/
    `cat` の参照ではディスクを読まず、ファイルの読み書き/コピーは連続ブロックをマルチセクターで
    転送します。フォーマット/マウント/FAT フラッシュも連続セクターをまとめ、`df` は使用ブロックを
    増分で追跡します。1 MiB 級の `DRAW.BMP` の保存・コピーも数十 ms 程度です。
  - 起動時にストレージを読み取り専用で調査し、各デバイスの GPT をスキャンして、起動ディスクの
    有効な RSFS ボリューム (なければ別の有効な RSFS ボリューム) をマウントします。QEMU 開発
    イメージ生成器 (`scripts/mkimg.py`) が空の RSFS パーティションを明示的に用意します。空または
    認識できない物理ボリュームはそのまま残し、初回使用前に root が明示的に `format`/`mkfs` を
    実行する必要があります。`./build.sh` でイメージを作り直しても既存の RSFS パーティションは
    保持されます。
  - パスは `/` 区切りで、絶対 (`/a/b`)・相対 (`a/b`)、`.`/`..`、先頭/重複 `/` に対応し最大
    127 バイトです。各名前は最大 32 バイトで、空白/`/`/`\`/制御文字、`.`/`..` は拒否します。
  - シェルから `ls`, `cd`, `pwd`, `mkdir`, `rmdir`, `cat`, `save`, `append`, `rm`, `touch`,
    `cp`, `mv`, `stat`, `df`, `fsck`, `format` (`mkfs`) でファイル/フォルダーを操作でき、
    GUI の `Files` アプリや Paint の `Save BMP...` ダイアログからもフォルダー選択・作成・
    ファイル名指定ができます。`cp`/`mv` の宛先が既存フォルダーなら元の名前を保ってその中へ
    コピー/移動し、空フォルダーのみ `rmdir` 可能です (ルート・現在フォルダー・祖先フォルダーは
    保護され、`mv` はフォルダーを自身や子孫フォルダーの中へ移動しません)。`save` で既存
    ファイルを上書きする際は `Overwrite? [y/N]` を確認します。
- **解像度変更**: シェルの `res WxH` (別名 `resolution`) で実行中に切り替えます。
  ウィンドウ/タスクバー/ターミナルのレイアウトと Paint キャンバス・アプリ状態を維持したまま
  再描画します。
  - **起動時の解像度自動調整**: 起動時に PCI ディスプレイコントローラーを
    読み取り専用で識別し、全 UEFI GOP ハンドルをスコア化 (対応 EDID タイミング →
    EDID 有無 → プライマリコンソール → 利用可能 32bpp モード → 解像度面積順) して、
    `EdidActive` → `EdidDiscovered` から推奨解像度・メーカー ID・製品コード・
    モニター名を読み取ります。EDID がないか非対応の場合はファームウェアの現在の GOP
    モードに合わせ、どちらも使えない場合のみ `1280x800` にフォールバックします
    (Bochs VBE では幅を 8 の倍数に切り下げ)。`/config/<user>/res` の手動設定は
    引き続き適用されます。
  - `res` (引数なし): 現在の解像度、バックエンド、自動/手動状態、検出された推奨モード、
    PCI GPU ベンダー/ID・GOP ハンドル数、EDID モニター情報、利用可能なモード一覧を表示。
  - `res auto` (`res reset`): 保存された手動解像度をクリアしてモニター/ドライバーの
    推奨モードに戻します。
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
  - 小さい解像度 (640x480, 800x600 など) では文字を縮小し、1280x800 より大きい解像度では
    最低 100% を保証する `min(w / 1280, h / 800)` の比率でウィンドウ、上部バー、
    タスクバー、ビットマップフォント、カーソル、固定 1080x500 アプリキャンバスも比例拡大
    (マウス座標の逆変換およびタスクバーに収まる整数フォント/カーソル倍率) するため、
    640x480 から 4K/5K まで Files/Paint/Clock/Monitor/Snake をそのまま操作できます。
    タスクバー自体は最低 100% の倍率と 16px 以上のラベルを維持するので、`scale 50` のように
    UI 倍率を下げても画面外に押し出されたりクリックしづらくなったりせず、Applications
    パネルも小さい画面に合わせて縮小されます。
  - **UI 倍率コマンド**: `scale` は現在の適用倍率 (自動/手動)、解像度、フォント/カーソル倍率を
    表示します。`scale 150`, `scale 1.5`, `scale 200%` で 50–400% (0.5–4.0) の手動倍率を
    設定し、`scale auto` (`scale reset`) で自動倍率に戻します。設定はユーザー別の
    `/config/<user>/scale` に保存され、起動時と `su` 後に再適用されます。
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
- **シェル別名**: `alias 名前=コマンド` (または `alias 名前 コマンド`) で永続別名を定義し、
  `alias [NAME]` で一覧/内容を表示、`unalias NAME...` または `unalias -a` で削除します。
  別名はコマンド位置 (行頭と `;`/`|` の後) で展開され、ループ保護付きで連鎖別名をたどり、
  後続引数を保持し、Tab 補完にも含まれます。ユーザー別の `/config/<user>/aliases` に
  保存され、起動時と `su` 後に読み込まれます。
- **2 つの入力経路**: PS/2 キーボードと COM1 シリアル。
- **ハードウェアプローブ**: `cpu` (CPUID)、`disk`/`storage [list|rescan|select N]`
  (ブロックデバイス、バックエンド/バス、セクターサイズ、容量、起動/データ役割、スキップ理由、
  RSFS 選択)、`date` (CMOS RTC UTC)、`memmap` (UEFI メモリマップ詳細)。RTC は読み取り前後で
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

ストレージテスト (QEMU/OVMF マトリクス): `python3 scripts/test_storage.py [TEST ...]`
— `python3 scripts/test_storage.py --list` でケース一覧を表示します。
`native_nvme_512`、`native_nvme_4kn`、`native_nvme_hotplug` ケースは
`--features force-native-nvme` で別の debug EFI をビルドするか
`RUSTOS_NATIVE_NVME_EFI` を指定し、`ExitBootServices()` 後のネイティブフォールバックと
`storage rescan` によるホットプラグ検出を検証します。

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
  VMDK に変換し VMX を作成します。バンドルはレガシー ATA PIO バックエンドで動作し、
  ファームウェアの Block I/O や Boot Services の維持に依存しないよう VMDK を `ide0:0` に
  接続します。VMware のファームウェアは仮想コントローラーとファームウェアのバージョンに
  応じて SATA、NVMe、SCSI ディスクを UEFI Block I/O として公開する場合がありますが、
  この経路はファームウェア依存で、このバンドルでは検証していません。ディスクが検出
  されない場合は `disk`/`storage` で確認し `ide0:0` に接続してください。ファームウェアが
  公開しないコントローラー向けのネイティブ NVMe フォールバックはありますが、VMware の
  NVMe は未検証で、ネイティブ AHCI/SCSI ドライバーは実装されていません。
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
| `help [TOPIC]` | グループ別コマンドヘルプ (`all`, `shell`, `files`, `text`, `system`, `users` または `COMMAND`; 追加トピック `pipes`, `redirect`, `terminal`) |
| `clear` | 画面クリア |
| `echo TXT` | TXT を出力 (`-n`, `-e`, `-E` 対応) |
| `info` | システム/CPU/フレームバッファ/マウス/割り込み情報 |
| `mem` | UEFI メモリマップ概要 |
| `memmap` | UEFI メモリマップ詳細 (base/pages/size/type) |
| `cpu` | CPUID ベンダー・ブランド・family/model・機能・ハイパーバイザー |
| `disk` | ブロックデバイス診断を表示 (バックエンド/バス、モデル、容量、ブロックサイズ、役割、スキップ/RSFS 状態) |
| `storage [list\|rescan\|select N]` | ストレージレポート表示、リムーバブルメディア変更後の再スキャン、デバイス N の選択 |
| `date` | CMOS RTC の現在時刻 (UTC) |
| `date set YYYY-MM-DD HH:MM:SS` | CMOS RTC 時刻設定 (`HH:MM:SS` のみ可) |
| `settime YYYY-MM-DD HH:MM:SS` | 時計設定 (`date set` と同じ) |
| `time` | `date` の別名 |
| `res` | 現在の解像度、自動/手動状態、推奨モード、対応モードを表示 |
| `res auto` | モニター/ドライバーの推奨モードに戻す (`/config/<user>/res` をクリア、別名 `res reset`) |
| `res WxH` | 実行中に解像度変更 (34 プリセットまたは 640x480..8192x8192 のカスタム) |
| `resolution WxH` | `res` の別名 |
| `scale [PCT\|auto\|reset]` | UI 倍率を表示/上書き (`auto`/`reset`, `50..400`, `0.5..4.0`, `150%`; `/config/<user>/scale` に保存) |
| `alias [NAME[=VALUE]]` | 別名の一覧/内容表示、または永続別名の定義・置換 (`alias NAME VALUE` も可; `/config/<user>/aliases` に保存、最大 64 件) |
| `unalias NAME...` | 別名を 1 つ以上削除 (`-a` で全削除; `/config/<user>/aliases` に保存) |
| `ls [OPTION...] [PATH...]` | RSFS フォルダー一覧 (既定: 現在フォルダー; `-l` で権限/所有者/グループ/サイズ/日時、ほか `-a`, `-h`, `-R`, `-F` など) |
| `cd PATH` | 現在フォルダー変更 (`.`/`..`/絶対・相対パス) |
| `pwd` | 現在フォルダーの絶対パスを表示 |
| `mkdir [-p] PATH...` | フォルダー作成 (`-p` は存在しない親も作成; 複数パス可) |
| `rmdir PATH...` | 空のフォルダーを削除 (`-p` は親も削除; ルート・現在フォルダー・祖先は拒否) |
| `cat [PATH...]` | RSFS ファイルの内容を出力 (ファイル引数なしならパイプ/リダイレクト入力を読む) |
| `save PATH TEXT...` | RSFS にテキストファイルを作成 (既存ファイルは上書き確認) |
| `append PATH TEXT...` | RSFS ファイル末尾にテキスト追加 |
| `rm PATH...` | RSFS ファイル削除 (`-r` はルート・現在フォルダー・祖先を保護しフォルダーを再帰削除; `-f` は存在しないファイルを無視) |
| `touch PATH...` | なければ空ファイル作成、既存ファイルは時刻更新 (`-c` は作成省略) |
| `cp [OPTION...] SRC... DST` | RSFS ファイルコピー (`-r`/`-R`/`-a` はフォルダー、`-p` は権限/所有者保持、`-n` は上書き防止; DST がフォルダーなら中へ、ファイルなら上書き) |
| `mv [OPTION...] SRC... DST` | RSFS ファイル/フォルダーの名前変更・移動 (`-n`, `-v`; DST がフォルダーなら中へ移動; フォルダーを自身/子孫へ移動不可) |
| `stat [OPTION...] PATH...` | RSFS 項目のメタデータ表示 (種類/サイズ/ブロック数/権限/所有者/グループ/更新時刻; `-c FORMAT` で独自出力) |
| `df` | RSFS 使用量表示 (既定 1K ブロック; `-h`, `-m`; `/` にマウント) |
| `fsck` | RSFS 整合性検査 (チェーン/サイズ/リーク/交差リンク/フォルダー親) |
| `format` | RSFS フォーマット (root 専用; 全ファイル削除) |
| `mkfs` | `format` の別名 (root 専用) |
| `ticks` | 起動後のタイマーティック |
| `uptime` | 起動後の経過時間 |
| `sleep N...` | PIT ティック基準で待機 (`s`/`m`/`h`/`d` 接尾辞と小数、合計最大 60 秒、`hlt` で待機) |
| `history` | コマンド履歴一覧 (16 件; ↑/↓ で呼び出し) |
| `sudo COMMAND...` | root パスワードで認証してコマンドを1回 root 権限で実行 (UID ごとに 15 分キャッシュ; `sudo su root` は root セッション維持) |
| `su [USER]` | アカウント切替 (別の非 root アカウントは対象パスワードが必要; 非 root の直接 `su root` は拒否; `/config` を再読込) |
| `useradd [-m] [-u UID] [-g GID] NAME` | ロック済みアカウント追加 (root 専用; `-m` は `/home/NAME` 作成) |
| `passwd [USER]` | 自分のパスワード変更 (root は任意のアカウントを変更可; 非 root は現在のパスワード確認) |
| `id [USER]` / `whoami` / `groups [USER]` | アカウント ID、ユーザー名、グループ表示 |
| `reboot` | 再起動 (ACPI/8042 リセット、トリプルフォールトフォールバック) |
| `shutdown` / `shutdown -now` | ACPI S5 で電源オフ |
| `halt` | CPU 停止 |
| `crash` | カーネルパニックを発生 (デモ) |

シェルでは次の GNU coreutils 互換コマンドも利用できます。既存のシェルコマンドと名前が
重なる `cat`, `cp`, `date`, `df`, `echo`, `ls`, `mkdir`, `mv`, `pwd`, `rm`, `rmdir`,
`sleep`, `stat`, `time`, `touch`, `uptime` は coreutils 実装で実行されます。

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

RSFS が空の状態で初回起動するとき、または `/etc/passwd` が存在しないときは、初回起動ウィザードが root パスワードと確認、ユーザー名、ユーザーパスワードと確認を入力させます（Tab/Enter で項目移動、パスワードは伏字で最低 4 文字）。ユーザー名は ASCII 英数字・`_`・`-` の 1–24 文字で英数字から始め、`root` は使用できません。アカウントとアカウント別のソルト付きパスワードハッシュ（SHA-256、1024 回反復）は `/etc/passwd`（モード `0600`、所有者 `root:root`）に保存されます。最初のユーザーは UID/GID 1000 と `/home/<名前>`（`0700`）で作成され、システムはそのユーザーのセッションとホームフォルダーで開始します（UID 1000 のアカウントがなければ root にフォールバック）。`sudo COMMAND [ARGS...]` は root パスワードで認証してコマンドを root 権限で1回実行し、認証成功後はその UID に対して15分間記憶します。`sudo su root`（または `sudo su`）は持続的な root セッションに切り替え、非 root ユーザーの直接の `su root` は拒否されます。`su [USER]` はアカウントを切り替え、別の非 root アカウントへ移る際は対象アカウントのパスワードが必要で、そのユーザーの `/config` 設定を再読み込みします。root はパスワードなしで切り替えられます。`sudo useradd [-m] [-u UID] [-g GID] NAME` でユーザーを追加できます（root 専用; UID/GID は 1000 から自動採番、GID 既定値は UID、`-m` は `0700` の `/home/NAME` を作成）。新規アカウントは `sudo passwd NAME` でパスワードを設定するまでロック（`!`）状態です。`passwd [USER]` は現在のアカウントのパスワードを変更し、root は任意のアカウントを変更できます。非 root が既存パスワードを変更する際は現在のパスワードを先に入力する必要があり、パスワードは最低 4 文字です。`id [USER]`, `whoami`, `groups [USER]`, `who`, `users`, `logname` は有効なアカウントを表示するかローカルアカウントを照会します。ユーザー別の設定は `/config/<ユーザー名>`（`/config` は `0755` `root:root`、各ユーザーディレクトリはそのユーザー所有の `0700`、ファイルは `0600`）に保存され、解像度（`res`）、UI 倍率（`scale`、`scale [auto|50..400|0.5..4.0]`）、デスクトップ壁紙プリセット（`wallpaper`）、シェル別名（`aliases`、1 行ごとに `name=command`）、シェル履歴（`history`）、ターミナル内部クリップボード（`clipboard`）が起動時と `su` 切り替え時に自動で読み込まれ、大部分は `Settings` アプリからも変更できます。RSFS はエントリごとに Unix 風の権限ビットと所有者/グループ ID を保存し（新規ファイル `0644`、新規フォルダー `0755`、作成者所有; ルートディレクトリは `0755` `root:root`）、ファイル操作に所有者/グループ/その他の読み書きビットとディレクトリの検索/一覧/作成チェックを適用し、root はチェックを回避します。所有者（または root）は `chmod` でモードを変更でき、`chown`/`chgrp` で所有権を変更できるのは root のみで、`format`/`mkfs` も root のみ実行できます。これはカーネル内のアカウント文脈であり、プロセス分離ではないため、カーネルコードや物理ディスクに対するセキュリティ境界ではありません。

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
src/main.rs           # UEFI エントリーポイント、起動順序、ディスプレイバックエンド選択、メモリマップ、初回起動ウィザード、kprint/パニック
src/display.rs        # 解像度プリセット/パーサー、VBE・SVGA・GOP バックエンド選択と実行時切替 API
src/svga.rs           # VMware SVGA II PCI レジスタ/FIFO ドライバー、SVGA_CMD_UPDATE プレゼンテーション
src/gop.rs            # UEFI GOP 実行時 SetMode (Boot Services 維持、ファームウェアテーブル/セグメント切替)
src/fb.rs             # フレームバッファテキストコンソール (文字グリッド、RGBX/BGRX、スクロールバック/選択) + GUI 描画/縮小ブリット + カーソル、倍率上書き、クリップボード
src/gui.rs            # デスクトップ (ステータスバー/共有ウィンドウ/Apps タスクバー)、初回起動アカウント設定ウィザード、アプリ切替・クリック・ドラッグ・ホバー・リサイズ・フルスクリーンイベントループ
src/apps.rs           # 内蔵アプリ: Paint, Clock, System Monitor, Snake + 共通描画ヘルパー
src/settings_app.rs   # Settings コントロールセンター (Appearance/Display/Aliases/About)、壁紙、解像度、倍率、別名編集
src/files_app.rs      # 内蔵 Files アプリ: RSFS フォルダー参照・名前変更・コピー/移動/削除
src/canvas.rs         # オフスクリーンキャンバス描画プリミティブ (線/円/テキスト/ブリット)
src/interrupts.rs     # GDT/TSS/IDT、PIC/PIT/PS2 キーボード+マウス、例外/IRQ ハンドラ、ファームウェア呼び出し後の IRQ 再設定
src/keyboard.rs       # スキャンコード set 1 -> ASCII、リングバッファ
src/mouse.rs          # PS/2 マウス 3 バイトパケットデコーダ -> カーソル移動
src/vmmouse.rs        # QEMU vmmouse 絶対座標ポインタードライバー (sysv64 ABI)
src/rtc.rs            # CMOS RTC 読み書き (UIP 確認 + 連続スナップショット検証、BCD/12・24 時間)
src/vbe.rs            # Bochs VBE DISPI 任意解像度実行時切替 (VRAM/アラインメント検証、失敗時復元)
src/cpu.rs            # CPUID プローブ (ベンダー/ブランド/機能/ハイパーバイザー)
src/block.rs          # 512 バイトブロック層: UEFI Block I/O + ATA PIO + ネイティブ NVMe バックエンド、4Kn RMW アダプター、診断
src/nvme.rs           # ネイティブ PCIe NVMe フォールバック (ポーリング admin/I/O キュー、identify、read/write/flush)
src/ata.rs            # レガシー primary-master ATA PIO バックエンド (LBA28 マルチセクター PIO、キャッシュフラッシュ)
src/rsfs.rs           # RSFS ファイルシステム (GPT 探索/読み取り専用プローブ/フォーマット/マウント、FAT/ディレクトリキャッシュ、パス/フォルダー、権限/所有者/グループメタデータ、バッチ I/O、読み書き/削除/df/fsck)
src/config.rs         # ユーザー別 /config/<user> 設定 (res/scale/wallpaper/aliases/history/clipboard、0700/0600、su 後の再適用)
src/users.rs          # アカウント、初回起動設定、ソルト付きパスワードハッシュ、現在の UID/GID、useradd/passwd/su ヘルパー
src/serial.rs         # COM1 16550 (インライン asm in/out)、ポーリング入力
src/shell.rs          # ラインエディタ (Shell::feed) + コマンド実行 (履歴/Tab、パイプ/リダイレクト、グループ別ヘルプ、GUI ボタン submit、scale/RSFS/アカウントコマンド)
src/coreutils/mod.rs  # GNU coreutils 互換内蔵ディスパッチ (date/echo/printf/seq/expr、id/groups/whoami、passwd/su/sudo/useradd、...)
src/coreutils/fs.rs   # ファイル/ディスクコマンド (ls/cp/mv/rm/mkdir/stat/df/du/touch/truncate/...)
src/coreutils/text.rs # テキストコマンド (cat/head/tail/wc/sort/uniq/cut/paste/grep/tr/od/...)
src/coreutils/hash.rs # ハッシュ/エンコードコマンド (md5sum/sha1sum/sha256sum/cksum/base32/base64)
src/coreutils/hashes.rs # extended hashes/encodings (sha224/384/512sum, b2sum, sum, basenc)
src/coreutils/extra.rs # arch, chmod/chown/chgrp/chcon, install, kill, link/ln, mkfifo/mknod, nice, numfmt, pr/...
src/coreutils/more.rs  # csplit, fmt, pr, ptx, tsort
src/allocator.rs      # 2 MiB 静的ヒープ
scripts/mkimg.py      # GPT + FAT32 ESP + 明示的な空 RSFS パーティションイメージ生成 (外部ツール不要)
scripts/test_storage.py # QEMU/OVMF ストレージテストマトリクス (ATA/UEFI NVMe/AHCI/USB, ネイティブ NVMe, 512B/4Kn, エラー, Boot Services)
scripts/mkvmware.sh   # VMware 用 VMDK + VMX + ブート ISO バンドル生成
scripts/mkefiiso.py   # FAT16 El Torito EFI ブート ISO 生成 (プラットフォーム ID パッチ)
build.sh / run.sh / run-gui.sh
```

## ライセンス

RustOS はフリーソフトウェアです。Free Software Foundation が発行する GNU General Public License のバージョン 3、または (任意で) それ以降のバージョンの条件に従って再配布および/または改変できます。

全文は [LICENSE](LICENSE) を参照してください (GPL-3.0-or-later)。GNU coreutils 互換コマンドは GNU coreutils (Copyright © Free Software Foundation, Inc.) の動作とアルゴリズムに基づく Rust 実装であり、同じライセンスで配布されます。
