# RustOS v0.3 — a bare-metal x86_64 OS in Rust (UEFI)

[English](README.md) | [한국어](README.ko.md) | [日本語](README.ja.md) | [简体中文](README.zh-CN.md) | [Español](README.es.md) | [Français](README.fr.md) | [Deutsch](README.de.md)

> **바이브 코딩**: RustOS는 바이브 코딩(vibe coding) 프로젝트입니다 — 자연어로 의도와 요구사항을 설명하면 AI 코딩 에이전트가 코드를 작성·테스트·반복 개선하는 대화형 AI 지원 개발 방식으로 만들어집니다.

**UEFI 애플리케이션(`EFI/BOOT/BOOTX64.EFI`)**으로 빌드되며, OVMF/PC UEFI 펌웨어가
실행한 뒤 32bpp 선형 프레임버퍼를 인계하고 커널이 CPU·화면·타이머·키보드·마우스·디스크를
직접 제어합니다. 화면 백엔드는 세 가지를 자동으로 선택합니다.

- **Bochs VBE DISPI** (QEMU `-vga std`, Bochs, VirtualBox): 임의의 `WxH` 모드를
  런타임에 직접 프로그래밍하고 `ExitBootServices()`로 부팅 서비스를 종료합니다.
- **VMware SVGA II** (VMware Workstation/ESXi, 15ad:0405): PCI BAR0 I/O 레지스터로
  임의의 `WxH` 모드를 직접 프로그래밍하고, BAR2 명령 FIFO의 `SVGA_CMD_UPDATE`로
  변경된 프레임버퍼 영역을 호스트 화면에 전달합니다. `ExitBootServices()`로 부팅
  서비스를 종료하므로 VMware UEFI GOP의 고정 모드 목록 제한을 받지 않습니다.
- **UEFI GOP** (VM이 아닌 실제 UEFI 하드웨어): 부팅 서비스를 유지한 채 런타임에
  펌웨어 `GOP->SetMode()`를 호출해 펌웨어가 제공하는 모드를 전환합니다.

```
UEFI (OVMF/실제 펌웨어) -> EFI/BOOT/BOOTX64.EFI (`#[entry] fn main` in src/main.rs)
   ├─ COM1 시리얼 + 2 MiB 정적 힙 초기화
   ├─ 디스플레이 백엔드 초기화 (1280x800 우선)
   │    ├─ Bochs VBE 있음: VBE 모드 설정 후 ExitBootServices()
   │    ├─ VMware SVGA II 있음: BAR0 레지스터 + BAR2 FIFO 설정 후 ExitBootServices()
   │    └─ 없음(실제 하드웨어): GOP 32bpp 모드 선택, 워치독 해제,
   │         Boot Services 유지 + 메모리 맵 스냅샷
   ├─ 자체 프레임버퍼 콘솔 + GUI 데스크톱 초기화 + 부팅 배너
   ├─ 로컬 APIC 비활성화, 8259 PIC 리맵 (0x20..0x2F)
   ├─ GDT/TSS + IDT (예외 핸들러, IST 더블폴트 스택)
   ├─ PIT 100 Hz (IRQ0) + PS/2 키보드 (IRQ1) + PS/2 마우스 / vmmouse (IRQ12)
   ├─ 스토리지 읽기 전용 프로브 후 GPT에서 RSFS 파티션을 찾아 마운트 (자동 포맷 없음)
   ├─ /etc/passwd가 없으면 첫 부팅 계정 설정 마법사 실행 (root 비밀번호 + 첫 사용자)
   ├─ 첫 사용자(UID 1000, /home/<이름>) 활성화, 계정이 없으면 root 사용
   └─ GUI 이벤트 루프 + PS/2 키보드 / 시리얼(COM1) 셸
```

## Features

- **UEFI 부팅**: `x86_64-unknown-uefi` 타깃과 `uefi` 크레이트를 사용해
  단일 `BOOTX64.EFI` 이미지로 빌드됩니다. 별도 어셈블리 부트로더나 링커 스크립트가
  필요 없습니다.
- **GUI 데스크톱**: 1280x800 기본 프레임버퍼에 직접 그리는 자체 데스크톱(런타임 해상도
  변경 시 창·작업표시줄·앱 레이아웃을 다시 계산하며, 작은 화면에서는 앱 캔버스를 자동 축소).
  라운드 모서리, 부드러운 그림자, 앱별 강조색을 사용하는 현대적인 "미드나이트 글래스"
  다크 테마를 적용했으며, 내장 앱과 첫 부팅 계정 설정 마법사도 같은 팔레트의 라운드
  카드/버튼/입력 필드/목록을 공유합니다.
  - 상단 상태바: 라운드 RustOS 로고/버전 타일, 상태 점이 있는 마우스 모드 pill
    (`vmmouse abs` / `PS/2 mouse`), 1초마다 갱신되는 CMOS RTC 실시간 UTC 시계 pill.
  - 공유 창: 부드러운 그림자와 앱별 색상 타이틀 아이콘, 호버 시 강조되는 라운드
    타이틀바 버튼을 갖춘 미드나이트 글래스 창과 한 번에 하나의 활성 앱.
    타이틀바를 드래그해 창을 옮겨도 앱 상태/스크롤백 텍스트가 유지되며, `X` 버튼으로
    닫고 작업표시줄의 `Apps` 런처에서 다시 엽니다. 작업표시줄에서 활성 앱 버튼을 다시
    누르면 창을 숨기고, 창이 숨겨지면 `Apps` 버튼을 안내하는 힌트 카드가 표시됩니다.
    타이틀바 버튼으로 최소화하거나 최대화/복원하고, 오른쪽 아래 모서리를 드래그해 크기를 조절합니다.
    타이틀바를 더블클릭하거나 위로 끌어 올려 포인터가 화면 맨 위에 닿으면 전체화면이 전환됩니다.
    전체화면에서는 상단 바와 작업표시줄이 숨겨지고 창이 화면 전체를 채우며, 타이틀바는 남아 있어
    더블클릭하거나 최대화/복원 버튼으로 해제할 수 있습니다. 전체화면을 나가면 이전의
    일반/최대화 창 크기와 위치가 복원됩니다.
  - 내장 앱 (작업표시줄의 Apps 런처에서 열거나 전환):
    - `Terminal`: 텍스트 콘솔 뷰포트(기본 72x32자)와 셸. 마우스 휠 또는 Page Up/Down으로 최대 512줄의 터미널 기록을 스크롤합니다.
      터미널 글자를 드래그해 선택하고 `Ctrl+Shift+C`로 RustOS 내부 클립보드에 복사한 뒤 `Ctrl+Shift+V`로 셸에 붙여넣습니다.
    - `Files`: RSFS 그래픽 파일 관리자. 현재 폴더 경로, 폴더 우선 목록(크기/날짜),
      `Up`/`Root`/`New Folder`/`Rename`/`Copy`/`Cut`/`Paste`/`Delete`/`Refresh`
      버튼과 페이지 이동을 제공합니다. 항목은 클릭해 선택하고 폴더는 두 번 클릭(또는
      Enter)으로 들어가며, 방향키 탐색, `Backspace` 상위 이동, `Ctrl+C`/`Ctrl+X`/
      `Ctrl+V`, `Ctrl+R` 단축키를 지원합니다. 모든 변경은 RSFS에 즉시 반영되어 셸과
      같은 파일 시스템을 공유합니다. 파일이나 폴더를 다른 폴더로 드래그해 이동할 수
      있고, 파일은 복사/붙여넣기, 폴더는 드래그 또는 `Cut`/`Paste`로 이동합니다.
      빈 폴더만 삭제할 수 있습니다.
    - `Paint`: 760x420 캔버스에 마우스 드래그로 그리기. 12색 팔레트, S/M/L 브러시,
      `Clear canvas` 버튼, `Save BMP...` 버튼(저장 대화상자에서 현재 폴더 표시·폴더
      진입/상위 이동/루트 이동/페이지 이동·새 폴더 생성·파일 선택·파일 이름 입력 후
      24비트 BMP로 인코딩해 RSFS에 저장, 확장자가 없으면 `.BMP` 자동 추가, 저장 중에는
      `Saving...` 표시). 대화상자에서는 방향키로 항목 선택·폴더 진입/상위 이동,
      Enter로 열기/저장, `Ctrl+U`로 입력 지우기, Esc로 닫기를 할 수 있고 마지막 저장
      폴더를 기억합니다. 그림은 앱을 전환해도 보존됩니다.
    - `Clock`: 아날로그 시계(시/분/초침, 눈금) + 큰 디지털 UTC 시각, 날짜/요일,
      초 진행 바. RTC를 읽어 1초마다 갱신됩니다.
    - `Monitor`: 업타임/틱/IRQ/패킷/포인터 모드/힙/RAM/비디오/CPU 요약과 최근
      마우스·키보드 IRQ 활동 막대 그래프.
    - `Snake`: 24x16 격자 스네이크 게임. 방향키/WASD 조종, `P` 일시정지,
      게임 오버 후 Space/Enter 또는 `Restart` 버튼으로 재시작. 점수/최고점/길이 표시.
    - `Settings`: 4개 사이드바 탭이 있는 제어 센터입니다. `Appearance`에서 실시간
      월페이퍼 프리셋(`Midnight`, `Aurora`, `Sunset`, `Graphite`)을 고르고,
      `Display`에서 해상도(모니터/드라이버 선호 모드로 돌아가는 `Auto` 버튼 포함)와
      UI 배율(`Auto`, `100%`, `125%`, `150%`, `200%`)을 바꾸고 감지된 GPU·선호 모드·
      EDID 모니터 정보를 표시하며, `Aliases`에서 셸 별명을 목록으로 보고 추가/삭제/전체 삭제할 수 있고
      (입력란에서 Enter로 추가), `About`에서 계정/세션 정보와 `Open Terminal`,
      `Reset wallpaper`, `Reset scale`, `Reboot`, `Shutdown` 작업을 제공합니다.
      변경 사항은 `/config/<user>`에 저장되고 즉시 적용됩니다.
  - 하단 작업표시줄: 떠 있는 라운드 작업표시줄로, 동적 버튼 두 개만 표시합니다. 즉
    `Apps` 런처 버튼과 창이 보일 때의 활성 앱 버튼(앱별 강조색 도트, 호버/클릭
    하이라이트, 활성 상태 점등)입니다. `Apps`를 누르면 7개 앱(`Terminal`, `Files`,
    `Paint`, `Clock`, `Monitor`, `Snake`, `Settings`) 그리드와 `SYSTEM` 행(`Help`,
    `Clear`, `Reboot`, `Shutdown`)으로 구성된 "Applications" 패널이 열리며, `Esc`를
    누르거나 바깥을 클릭하면 닫힙니다. 시스템 명령은 터미널로 전환해 셸 명령을 실행하고
    창이 닫혀 있어도 다시 엽니다. 작업표시줄은 화면 하단에 고정되며 UI 배율과 무관하게
    최소 100% 배율과 16px 글자를 유지하므로 `scale 50` 같은 낮은 배율에서도 읽고 클릭할
    수 있습니다.
  - 앱 프레임은 오프스크린 버퍼(1080x500)에 그린 뒤 한 번에 블릿하고, 창 드래그는
    기존 픽셀을 복사하므로 갱신 시 깜빡임이 없습니다. VMware SVGA에서는 변경된
    픽셀들의 바운딩 박스만 `SVGA_CMD_UPDATE`로 보내므로 4K/5K에서도 입력 반응이
    유지됩니다.
- **RSFS 파일 시스템**: OS가 직접 만든 자체 파일 시스템.
  - 개발용 디스크 이미지의 GPT에 `RustOS RSFS` 타입 파티션(32 MiB)이 있으며,
    커널은 사용 가능한 각 블록 장치의 GPT 엔트리를 스캔해 파티션을 찾습니다.
    FAT32 ESP와는 완전히 별개입니다.
  - 온디스크 구조: 슈퍼블록(`RSFS` 매직/버전/레이아웃) + 블록 체인 테이블(FAT 역할) +
    공유 디렉터리 엔트리 테이블(64바이트 엔트리 512개) + 데이터 블록. 각 엔트리는
    이름/크기/수정 시각/첫 데이터 블록(블록 체인은 FAT 테이블에 저장)과 함께 플래그
    (`flags` 40번 바이트: bit 0 사용 중, bit 1 폴더), 부모 폴더 ID(`parent` 52번 바이트,
    루트는 0), 권한(`mode` 49번 바이트), 소유자/그룹 ID(`uid` 56번 바이트, `gid` 60번
    바이트)를 원래 형식에서 예약되어 있던 바이트에 저장합니다. 기존 v1 파티션의 플랫
    엔트리는 기본 권한(폴더 `0755`, 파일 `0644`)의 `parent=0` 일반 파일로 자연스럽게
    호환되며 버전은 1을 유지합니다. 빈 파일과 여러 블록에 걸친 큰 파일, 중첩 폴더를
    지원합니다.
  - 각 엔트리는 Unix 스타일 권한 비트와 소유자/그룹 ID를 저장합니다(`chmod`, `chown`,
    `chgrp`). 새 파일은 `0644`, 새 폴더는 `0755`가 기본이며 생성한 사용자가 소유합니다.
    루트 디렉터리는 `0755`, `root:root`(0:0)입니다. 읽기/쓰기와 디렉터리 탐색/목록/생성
    검사는 소유자/그룹/기타 비트를 따르며 root는 이를 우회합니다. 소유자 또는 root만
    `chmod`할 수 있고 소유권 변경은 root만 가능합니다. `ls -l`과 `stat`은 저장된 권한과
    ID를 표시합니다. `format`/`mkfs`는 root만 실행할 수 있습니다.
  - 스토리지 계층: `src/block.rs`가 RSFS에 512바이트 논리 섹터를 제공하며, 백엔드는
    UEFI Block I/O(펌웨어가 노출하는 NVMe, SATA/AHCI, USB 대용량 저장장치), 레거시
    primary-master ATA PIO(LBA28 멀티섹터 `REP INSW/OUTSW`, QEMU/IDE 및 Boot Services를
    종료하는 경로용), 그리고 펌웨어가 사용 가능한 Block I/O로 노출하지 않는 컨트롤러를
    위한 폴링 방식 네이티브 PCIe NVMe 폴백(`src/nvme.rs`)의 세 가지입니다. 512바이트/
    2Kn/4Kn 논리 블록 장치를 512바이트 어댑터로 지원하며, 4Kn 미디어의 부분 블록 갱신은
    읽기-수정-쓰기를 사용하고 RSFS v1 온디스크 레이아웃은 그대로 유지합니다. 읽기 전용
    미디어, 이동식 미디어 교체, 쓰기 캐시 플러시, I/O 오류를 감지해 보고합니다. UEFI
    Block I/O는 Boot Services를 유지하며 `ExitBootServices()` 이후에는 절대 호출하지
    않습니다. 네이티브 ATA와 네이티브 NVMe 폴백은 Boot Services를 종료하는 경로에서도
    계속 사용할 수 있습니다. 네이티브 NVMe 드라이버는 컨트롤러당 활성 네임스페이스
    하나와 폴링 I/O 큐 하나, 4 KiB 컨트롤러 페이지 크기, 8 KiB DMA 전송 창을 지원하며
    MSI/MSI-X, IOMMU 매핑, 핫 제거/리셋 복구는 지원하지 않습니다. 런타임에 추가된
    컨트롤러는 상위 브리지에 여유 메모리 창이 있으면 `storage rescan`으로 인식합니다.
    펌웨어 Block I/O로 이미 사용할 수 있는 컨트롤러는 펌웨어에 맡깁니다. 네이티브
    AHCI/SCSI/USB 컨트롤러 드라이버는
    미구현이므로 해당 장치는 계속 펌웨어 UEFI Block I/O에 의존합니다. 테스트용으로
    `./build.sh --features force-native-nvme`로 빌드해 네이티브 폴백을 실행할 수 있습니다.
    USB 입력은 Boot Services가 활성화된 동안 펌웨어가 노출한 HID 부트 키보드와 마우스를
    `EFI_USB_IO_PROTOCOL` 동기 폴링으로 지원합니다. 이 경로는 실험적이며 USB 컨트롤러와
    HID 프로토콜의 펌웨어 구현에 따라 동작이 달라질 수 있습니다.
  - 디렉터리 엔트리 테이블(32 KiB)과 FAT를 메모리에 캐시해 `ls`/`stat`/`cat` 조회 시
    디스크를 읽지 않으며, 파일 읽기/쓰기/복사는 연속 블록을 멀티섹터 배치로 전송합니다.
    포맷/마운트/FAT 플러시도 연속 섹터를 묶어 처리하고, `df`는 사용 블록 수를
    증분 추적합니다. 1 MiB급 `DRAW.BMP` 저장·복사도 수십 ms 수준입니다.
  - 부팅 시 스토리지를 읽기 전용으로 프로브해 각 장치의 GPT를 스캔하고, 부팅 디스크의
    유효한 RSFS 볼륨(없으면 다른 유효한 RSFS 볼륨)을 마운트합니다. QEMU 개발 이미지
    생성기(`scripts/mkimg.py`)가 빈 RSFS 파티션을 명시적으로 준비하며, 비어 있거나
    인식할 수 없는 물리 볼륨은 그대로 두고 처음 사용하기 전에 root가 명시적으로
    `format`/`mkfs`해야 합니다. `./build.sh`로 이미지를 다시 만들어도 기존 RSFS 파티션은
    보존됩니다.
  - 경로는 `/` 구분자, 절대(`/a/b`)·상대(`a/b`) 경로, `.`/`..`, 선행/중복 `/`를
    지원하며 최대 127바이트입니다. 각 이름은 최대 32바이트이고 공백/`/`/`\`/제어문자,
    `.`/`..` 이름은 거부합니다.
  - 셸에서 `ls`, `cd`, `pwd`, `mkdir`, `rmdir`, `cat`, `save`, `append`, `rm`, `touch`,
    `cp`, `mv`, `stat`, `df`, `fsck`, `format`(`mkfs`)로 직접 파일/폴더를 다루고,
    GUI `Files` 앱에서 폴더 탐색·새 폴더·이름 변경·복사/이동·삭제를 하거나,
    Paint 앱의 `Save BMP...` 대화상자로 폴더를 고르거나 새 폴더를 만든 뒤 원하는
    파일 이름으로 그림을 저장할 수 있습니다. `cp`/`mv`의 대상이 기존 폴더면 그 안으로
    원래 이름을 유지해 복사/이동하며, 빈 폴더만 `rmdir`할 수 있습니다(루트·현재 폴더·그
    조상 폴더는 보호되며, `mv`는 폴더를 자기 자신이나 자손 폴더 안으로 옮기지 않습니다).
    `save`로 이미 존재하는 파일을 덮어쓰려 하면 `Overwrite? [y/N]` 확인을 먼저 묻습니다.
- **해상도 변경**: 셸의 `res WxH`(별칭 `resolution`)로 실행 중에 전환합니다.
  창/작업표시줄/터미널 레이아웃과 Paint 캔버스·앱 상태를 유지한 채 다시 그립니다.
  - **부팅 기본 해상도 자동 맞춤**: 부팅 시 PCI 디스플레이 컨트롤러를 읽기
    전용으로 식별하고 모든 UEFI GOP 핸들을 점수화(지원되는 EDID 타이밍 →
    EDID 존재 → 기본 콘솔 핸들 → 사용 가능 32bpp 모드 → 해상도 면적 순)한 뒤,
    `EdidActive` → `EdidDiscovered`에서 모니터 기본 해상도·제조사·제품코드·이름
    디스크립터를 읽습니다. EDID가 없거나 지원되지 않으면 펌웨어 현재 GOP 모드를
    따르고, 둘 다 불가할 때만 `1280x800`으로 폴백합니다(Bochs VBE는 폭을 8의
    배수로 내림). `/config/<user>/res`에 저장된 수동 해상도는 기존처럼 적용됩니다.
  - `res`(인자 없음): 현재 해상도, 백엔드, 자동/수동 여부, 선호 모드, PCI GPU
    벤더/ID 및 GOP 핸들 수, EDID 모니터 정보, 사용 가능한 모드 목록을 표시합니다.
  - `res auto`(`res reset`): 저장된 수동 해상도를 지우고 모니터/드라이버 선호
    모드로 되돌립니다.
  - **프리셋 34종**: 640x480, 720x480, 720x576, 800x600, 832x624, 960x540,
    960x640, 1024x600, 1024x768, 1152x864, 1280x720, 1280x768, 1280x800,
    1280x960, 1280x1024, 1360x768, 1366x768, 1400x1050, 1440x900, 1600x900,
    1600x1200, 1680x1050, 1920x1080, 1920x1200, 1920x1440, 2048x1152,
    2048x1536, 2560x1080, 2560x1440, 2560x1600, 3440x1440, 3840x2160,
    4096x2160, 5120x2880.
  - **사용자 지정 해상도**: `res 1232x776`처럼 640x480..8192x8192 범위의 임의
    `WxH`를 지정할 수 있습니다.
  - **Bochs VBE 경로**: `W`가 8의 배수이고 32bpp 프레임버퍼가 비디오 메모리
    (실행 스크립트에서는 64 MiB)에 들어가야 합니다. 1366x768처럼 폭이 8의 배수가
    아닌 모드는 QEMU VBE가 폭을 8 단위로 잘라내므로 명확한 오류를 냅니다
    (대신 `1360x768` 또는 GOP 경로의 `1366x768` 사용). 64 MiB로 5120x2880까지 지원.
  - **VMware SVGA 경로**: PCI 15ad:0405(SVGA II)의 BAR0 레거시 I/O 레지스터로
    `SVGA_REG_ENABLE`, `SVGA_REG_WIDTH/HEIGHT`, `PITCHLOCK`을 직접 설정합니다.
    BAR2 FIFO를 초기화하고 32bpp 선형 모드가 64 MiB VRAM과 `svga.maxWidth`/
    `maxHeight` 한도에 들어가면 34종 프리셋과 임의 `WxH`(예: 1366x768, 5120x2880)를
    모두 즉시 전환할 수 있습니다. VMware 호스트 화면은 VRAM을 계속 스캔하지 않으므로
    프레임버퍼를 그린 뒤 변경 영역의 `SVGA_CMD_UPDATE`를 FIFO에 넣고 `SVGA_REG_SYNC`로
    전달합니다. SVGA3처럼 FIFO가 GMR 기반인 변형은 무리하게 구동하지 않고 UEFI GOP로
    폴백합니다.
  - **UEFI GOP 경로(실제 하드웨어)**: 펌웨어가 광고하는 32bpp RGBX/BGRX 선형
    모드만 선택할 수 있으며, `res` 목록에 실제 사용 가능한 모드가 표시됩니다.
    Boot Services를 유지하므로 `ExitBootServices` 이후에는 불가능한 런타임
    `SetMode`가 동작합니다. 런타임 호출 동안에는 펌웨어의 원래 GDTR/IDTR과
    세그먼트 선택자를 복원하고, 복귀 후 커널 GDT/IDT/세그먼트를 되돌립니다.
    펌웨어 `SetMode`가 PIC/PIT/APIC를 건드릴 수 있어 호출 후 타이머/IRQ를 재무장합니다.
  - 작은 해상도(640x480, 800x600 등)에서는 글자를 축소하고, 1280x800보다 큰
    해상도에서는 최소 100%를 보장하는 `min(w / 1280, h / 800)` 비율로 창, 상단바,
    작업표시줄, 비트맵 폰트, 마우스 커서, 고정 1080x500 앱 캔버스도 함께 확대(마우스
    좌표 역변환 및 작업표시줄에 맞춘 정수 폰트/커서 배율 적용)하여 640x480부터
    4K/5K까지 같은 비율로 Files/Paint/Clock/Monitor/Snake를 조작할 수 있습니다.
    작업표시줄 자체는 최소 100% 배율과 16px 이상의 글자를 유지하므로 `scale 50`처럼
    UI 배율을 낮춰도 화면 밖으로 밀리거나 클릭하기 어려워지지 않으며, Applications
    패널도 작은 화면에 맞게 축소됩니다.
  - **UI 배율 명령**: `scale`은 현재 적용 배율(자동/수동), 해상도, 폰트/커서 배율을
    표시합니다. `scale 150`, `scale 1.5`, `scale 200%`는 50–400%(0.5–4.0) 범위에서 수동
    배율을 설정하고, `scale auto`(`scale reset`)는 자동 배율로 되돌립니다. 설정은
    사용자별 `/config/<user>/scale`에 저장되며 부팅 시와 `su` 후에 다시 적용됩니다.
  - 실제 하드웨어 없이 GOP 경로를 검증하려면 `./build.sh --features force-gop`로
    빌드해 QEMU에서도 VBE를 건너뛰고 UEFI GOP 런타임 전환 경로를 사용합니다.
- **시계 설정**: `date set YYYY-MM-DD HH:MM:SS` 또는 `settime`으로 CMOS RTC를
  직접 설정합니다(`HH:MM:SS`만 주면 날짜는 유지). `date`/`time`으로 현재 UTC를 확인합니다.
  OS가 표시하는 시계(상태바/Clock 앱/`date`/RSFS 타임스탬프)는 `src/rtc.rs`의
  `CLOCK_OFFSET_SECS`만큼 하드웨어 RTC보다 늦게 표시하며, 현재 `-60`초(1분 늦춤)로
  설정되어 있습니다. `date set`은 표시 시계 기준으로 입력한 시각이 보이도록
  RTC에 기록합니다.
- **자체 콘솔**: UEFI GOP 32bpp 선형 프레임버퍼(RGBX/BGRX 자동 대응)에 직접
  비트맵 폰트(8x8, 2x 스케일)를 그립니다. 문자 그리드를 유지해 창 이동/숨김
  후에도 텍스트를 그대로 재렌더링합니다. 스크롤, 백스페이스, 줄바꿈 처리 지원.
- **마우스**: PS/2 마우스(IRQ12) 3바이트 패킷 디코더 + QEMU `vmmouse` 절대 좌표 모드 +
  프레임버퍼 위에 직접 그리는 소프트웨어 화살표 커서(픽셀 백업/복원).
  `vmmouse`가 없으면 PS/2 상대 이동으로 자동 폴백하며, 두 경우 모두 동일한
  `mouse::BUTTONS` 상태로 GUI 클릭/드래그를 처리합니다.
- **성능 최적화**: release 빌드는 `opt-level=3` + fat LTO + `codegen-units=1`로
  빌드합니다. 프레임버퍼 글리프는 스캔라인 버퍼를 행 단위(`rep movsd`/`rep stosd`)로
  복사하고, 앱 캔버스 텍스트는 런(run) 단위로 기록하며, 축소 표시 블릿은 고정소수점
  스텝으로 정수 나눗셈을 제거했습니다. 이벤트 루프는 마우스 이동이 대기 중일 때만
  커서를 다시 그려 유휴 상태에서 호스트 화면 갱신을 발생시키지 않습니다.
- **자체 인터럽트**: GDT/TSS(더블폴트 IST), IDT, 모든 x86 예외 핸들러, 스푸리어스 IRQ 처리.
- **타이머**: PIT 100 Hz → `ticks` 증가, `uptime` 표시.
- **키보드**: PS/2 i8042 초기화(IRQ1 + set2→set1 translation + 스캔 활성화),
  US 배열, Shift/Caps Lock, 백스페이스, Ctrl+C(좌/우 Ctrl), 키패드 Enter/Slash.
- **셸 편집**: ↑/↓ 명령 히스토리(16개, 시리얼 `ESC[A/B` 포함), Tab 명령 자동완성.
- **셸 별명**: `alias 이름=명령`(또는 `alias 이름 명령`)으로 영구 별명을 정의하고,
  `alias [NAME]`으로 목록/내용을 보며, `unalias NAME...` 또는 `unalias -a`로 삭제합니다.
  별명은 명령 위치(줄 시작과 `;`/`|` 뒤)에서 확장되고, 루프 보호와 함께 연쇄 별명을
  따르며, 뒤 인자를 유지하고 Tab 완성에도 포함됩니다. 사용자별
  `/config/<user>/aliases`에 저장되어 부팅 시와 `su` 후에 불러옵니다.
- **입력 경로 2개**: PS/2 키보드와 COM1 시리얼.
- **하드웨어 프로브**: `cpu`(CPUID), `disk`/`storage [list|rescan|select N]`
  (블록 장치, 백엔드/버스, 섹터 크기, 용량, 부팅/데이터 역할, 건너뛴 이유, RSFS 선택),
  `date`(CMOS RTC UTC), `memmap`(UEFI 메모리 맵 상세).
  RTC는 업데이트 진행 플래그(UIP)를 읽기 전후로 확인하고 연속 두 스냅샷이 일치할
  때만 채택해, 분/초 경계에서 한 번에 튀는 오독을 방지합니다.
- **힙 할당자**: 2 MiB BSS 힙 (`linked_list_allocator`).
- **패닉 화면**: 패닉 메시지를 화면과 시리얼에 출력 후 정지.
- **전원 제어**: `reboot`(ACPI 0xCF9 + 8042 리셋, 트리플폴트 폴백), `shutdown` /
  `shutdown -now`(ACPI S5).

## Requirements

- Rust **nightly** (`abi_x86_interrupt` 기능 사용) + `x86_64-unknown-uefi` 타깃
  (`rust-toolchain.toml`이 자동 선택)
- `qemu-system-x86_64` 및 `edk2-ovmf` (OVMF UEFI 펌웨어), `python3`
  - Arch: `sudo pacman -S qemu-system-x86 edk2-ovmf python`

## Build

```sh
./build.sh            # dev 빌드 (opt-level = 2 로 기본 최적화)
./build.sh --release  # release 빌드
# -> target/esp/EFI/BOOT/BOOTX64.EFI
# -> target/rustos-efi.img  (GPT + FAT32 ESP + RSFS 파티션, 67 MiB)
```

스토리지 테스트(QEMU/OVMF 매트릭스): `python3 scripts/test_storage.py [TEST ...]`
— `python3 scripts/test_storage.py --list`로 테스트 목록을 확인합니다.
`native_nvme_512`, `native_nvme_4kn`, `native_nvme_hotplug` 케이스는
`--features force-native-nvme`로 별도 debug EFI를 빌드하거나 `RUSTOS_NATIVE_NVME_EFI`를
사용해 `ExitBootServices()` 이후의 네이티브 폴백과 `storage rescan` 핫플러그 인식을
검증합니다.

### VMware 번들 / UEFI 부팅 ISO

```sh
./build.sh --release
./scripts/mkvmware.sh
# -> target/vmware/RustOS/RustOS.vmx   (VMware Workstation UEFI VM)
# -> target/vmware/RustOS/RustOS.vmdk  (IDE monolithicSparse 디스크)
# -> target/rustos.iso                (UEFI El Torito 부팅 ISO)
# -> target/vmware/RustOS/RustOS.iso   (ISO 사본)
```

- `scripts/mkvmware.sh`는 `target/rustos-efi.img`를 `qemu-img`로
  `adapter_type=ide` VMDK로 변환하고 VMX를 작성합니다. 번들은 레거시 ATA PIO
  백엔드로 동작하며 펌웨어 Block I/O나 Boot Services 유지에 의존하지 않도록
  VMDK를 `ide0:0`에 연결합니다. VMware 펌웨어는 가상 컨트롤러와 펌웨어 버전에
  따라 SATA, NVMe 또는 SCSI 디스크를 UEFI Block I/O로 노출할 수도 있지만, 이
  경로는 펌웨어 의존적이며 이 번들에서 검증되지 않았습니다. 디스크가 감지되지
  않으면 `disk`/`storage`로 확인하고 `ide0:0`에 연결하십시오. 펌웨어가 노출하지
  않는 컨트롤러용 네이티브 NVMe 폴백이 있지만 VMware NVMe는 아직 검증되지 않았고
  네이티브 AHCI/SCSI 드라이버는 구현되지 않았습니다.
- `scripts/mkefiiso.py`는 `EFI/BOOT/BOOTX64.EFI`를 담은 4 MiB FAT16 El Torito
  부팅 이미지를 만들고, VMware 번들 `mkisofs`(없으면 시스템 `mkisofs`/`genisoimage`/
  `xorriso`)로 ISO를 만든 뒤 El Torito 플랫폼 ID를 EFI(`0xEF`)로 패치합니다.
  ISO에는 RSFS 파티션이 없으므로 부팅 시 `[warn] RSFS: RSFS is not mounted`가
  출력되고 파일 명령만 사용할 수 없으며, 셸과 GUI 데스크톱은 정상 동작합니다.
- **VMware Workstation 사용**: `target/vmware/RustOS/RustOS.vmx`를 열고 전원을
  켭니다(`vmrun start target/vmware/RustOS/RustOS.vmx gui`). 펌웨어는 UEFI,
  메모리 512 MiB, 디스크는 IDE VMDK, VRAM 64 MiB, `svga.maxWidth=5120` /
  `svga.maxHeight=2880`이며 시리얼 로그는 VM 폴더의 `serial.log`에 기록됩니다.
  VMware SVGA II 네이티브 백엔드로 부팅해 `ExitBootServices` 후에도 34종 프리셋과
  사용자 지정 `res WxH`가 모두 동작합니다(1366x768, 3840x2160, 5120x2880 포함).
  테스트 환경(Workstation 26)에서 VNC/호스트 화면 표시, 모드 전환 후 전체 프레임
  갱신, vmmouse 클릭·드래그, Paint 저장 대화상자의 폴더 생성·이동·파일 이름 지정
  저장, 640x480 축소 레이아웃까지 확인했습니다.
- **ISO 단독 부팅**: VMware에서 새 VM을 만들 때 펌웨어를 UEFI로, CD/DVD에
  `target/rustos.iso`(또는 번들 `RustOS.iso`)를 지정합니다. 별도 디스크가 없으므로
  RSFS 경고 후 셸/GUI로 진입합니다. 지속적인 파일 저장이 필요하면 VMDK/VMX를
  사용하세요.
- **헤드리스/VNC**: 기본 VMX에는 VNC가 꺼져 있습니다. 화면을 VNC로 보려면
  VMX에 `RemoteDisplay.vnc.enabled = "TRUE"`와 `RemoteDisplay.vnc.port = "5901"`을
  추가합니다.

## Run

```sh
./run.sh       # headless: 시리얼 콘솔이 터미널에 연결
./run-gui.sh   # GUI 창 (1280x800 데스크톱, 시리얼도 터미널에 연결)
```

`run.sh` / `run-gui.sh`는 시스템에 설치된 `OVMF_CODE` / `OVMF_VARS`를 찾아
`target/rustos-efi.img`를 `-machine pc` + `-vga std` + `-global VGA.vgamem_mb=64`로
부팅합니다(64 MiB 비디오 메모리로 5120x2880까지 지원).
`run-gui.sh`는 X11/XWayland(`GDK_BACKEND=x11`)에서 GTK 창을 띄우며, vmmouse가
호스트 포인터를 절대 좌표로 전달하므로 별도 포인터 그랩 없이 동작합니다.
`-display gtk,show-menubar=off,zoom-to-fit=off`와 `GDK_SCALE=1`/`GDK_DPI_SCALE=1`로
메뉴바와 호스트 스케일링을 끄므로, 호스트 화면에 들어가는 해상도(예: 1920x1080)는
GTK 창 크기와 게스트 프레임버퍼가 1:1 픽셀로 일치합니다. 호스트 모니터보다 큰
해상도는 게스트 쪽은 정상 전환되지만 창 일부가 호스트 화면 밖으로 나갈 수 있습니다.
GUI에서도 키보드(PS/2)와 시리얼 입력은 모두 같은 셸로 들어갑니다.

## Shell commands

| 명령 | 설명 |
|---|---|
| `help [TOPIC]` | 묶음별 명령 도움말 (`all`, `shell`, `files`, `text`, `system`, `users` 또는 `COMMAND`; 추가 토픽 `pipes`, `redirect`, `terminal`) |
| `clear` | 화면 지우기 |
| `echo TXT` | TXT 출력 (`-n`, `-e`, `-E` 지원) |
| `info` | 시스템/CPU/프레임버퍼/마우스/인터럽트 정보 |
| `mem` | UEFI 메모리 맵 요약 |
| `memmap` | UEFI 메모리 맵 상세 (base/pages/size/type) |
| `cpu` | CPUID 벤더·브랜드·family/model·기능·하이퍼바이저 |
| `disk` | 블록 장치 진단 표시 (백엔드/버스, 모델, 용량, 블록 크기, 역할, 건너뜀/RSFS 상태) |
| `storage [list\|rescan\|select N]` | 스토리지 보고서 표시, 이동식 미디어 변경 후 재탐색, 장치 N 선택 |
| `date` | CMOS RTC 현재 시각 (UTC) |
| `date set YYYY-MM-DD HH:MM:SS` | CMOS RTC 시각 설정 (`HH:MM:SS`만 가능) |
| `settime YYYY-MM-DD HH:MM:SS` | 시계 설정 (`date set`과 동일) |
| `time` | `date`의 별칭 |
| `res` | 현재 해상도, 자동/수동 상태, 선호 모드, 지원 모드 표시 |
| `res auto` | 모니터/드라이버 선호 모드로 복귀 (`/config/<user>/res` 초기화, 별칭 `res reset`) |
| `res WxH` | 실행 중 해상도 변경 (프리셋 34종 또는 640x480..8192x8192 사용자 지정) |
| `resolution WxH` | `res`의 별칭 |
| `scale [PCT\|auto\|reset]` | UI 배율 표시/재정의 (`auto`/`reset`, `50..400`, `0.5..4.0`, `150%`; `/config/<user>/scale`에 저장) |
| `alias [NAME[=VALUE]]` | 별명 목록/내용 표시 또는 영구 별명 정의·교체 (`alias NAME VALUE`도 허용; `/config/<user>/aliases`에 저장, 최대 64개) |
| `unalias NAME...` | 별명 하나 이상 삭제 (`-a`는 전체 삭제; `/config/<user>/aliases`에 저장) |
| `ls [OPTION...] [PATH...]` | RSFS 폴더 목록 (기본: 현재 폴더; `-l`은 권한/소유자/그룹/크기/날짜, 그 외 `-a`, `-h`, `-R`, `-F` 등) |
| `cd PATH` | 현재 폴더 변경 (`.`/`..`/절대·상대 경로) |
| `pwd` | 현재 폴더 절대 경로 표시 |
| `mkdir [-p] PATH...` | 폴더 생성 (`-p`는 없는 상위 폴더도 함께 생성; 여러 경로 허용) |
| `rmdir PATH...` | 빈 폴더 삭제 (`-p`는 상위 폴더도 삭제; 루트·현재 폴더·조상 폴더는 거부) |
| `cat [PATH...]` | RSFS 파일 내용 출력 (파일 인자가 없으면 파이프/리다이렉션 입력을 읽음) |
| `save PATH TEXT...` | RSFS에 텍스트 파일 생성 (기존 파일이면 덮어쓰기 확인) |
| `append PATH TEXT...` | RSFS 파일 끝에 텍스트 추가 |
| `rm PATH...` | RSFS 파일 삭제 (`-r`은 루트·현재 폴더·조상 폴더를 보호하며 폴더를 재귀 삭제; `-f`는 없는 파일 무시) |
| `touch PATH...` | 없으면 빈 파일 생성, 기존 파일은 시각 갱신 (`-c`는 생성 생략) |
| `cp [OPTION...] SRC... DST` | RSFS 파일 복사 (`-r`/`-R`/`-a`는 폴더 복사, `-p`는 권한/소유자 보존, `-n`은 덮어쓰기 방지; DST가 폴더면 그 안에 복사, 파일이면 덮어쓰기) |
| `mv [OPTION...] SRC... DST` | RSFS 파일/폴더 이름 변경·이동 (`-n`, `-v`; DST가 폴더면 그 안으로 이동; 폴더를 자기 자신/자손으로 이동 불가) |
| `stat [OPTION...] PATH...` | RSFS 항목 메타데이터 표시 (종류/크기/블록 수/권한/소유자/그룹/수정 시각; `-c FORMAT` 사용자 지정 출력) |
| `df` | RSFS 사용량 표시 (기본 1K 블록; `-h`, `-m`; `/`에 마운트) |
| `fsck` | RSFS 무결성 검사 (체인/크기/누수/교차 링크/폴더 부모) |
| `format` | RSFS 포맷 (root 전용; 모든 파일 삭제) |
| `mkfs` | `format`의 별칭 (root 전용) |
| `ticks` | 부팅 이후 타이머 틱 |
| `uptime` | 부팅 이후 시간 |
| `sleep N...` | PIT 틱 기준 대기 (`s`/`m`/`h`/`d` 접미사와 소수 지원, 최대 60초, `hlt`로 유휴) |
| `history` | 명령 히스토리 목록 (16개; ↑/↓로 소환) |
| `sudo COMMAND...` | root 비밀번호로 인증한 뒤 명령 하나를 root 권한으로 실행 (UID별 15분 캐시; `sudo su root`는 root 세션 유지) |
| `su [USER]` | 계정 전환 (다른 비-root 계정은 대상 비밀번호 필요; 비-root의 직접 `su root`는 거부; `/config` 재적용) |
| `useradd [-m] [-u UID] [-g GID] NAME` | 잠긴 계정 추가 (root 전용; `-m`은 `/home/NAME` 생성) |
| `passwd [USER]` | 자기 비밀번호 변경 (root는 임의 계정 변경 가능; 비-root는 기존 비밀번호 확인) |
| `id [USER]` / `whoami` / `groups [USER]` | 계정 ID, 사용자 이름, 그룹 표시 |
| `reboot` | 재부팅 (ACPI/8042 리셋, 트리플폴트 폴백) |
| `shutdown` / `shutdown -now` | ACPI S5 전원 끄기 |
| `halt` | CPU 정지 |
| `crash` | 커널 패닉 발생 (데모) |

다음 GNU coreutils 호환 명령도 셸에서 사용할 수 있습니다. 기존 셸 명령과
이름이 겹치는 `cat`, `cp`, `date`, `df`, `echo`, `ls`, `mkdir`, `mv`, `pwd`,
`rm`, `rmdir`, `sleep`, `stat`, `time`, `touch`, `uptime`은 coreutils 구현으로 실행됩니다.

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

GNU coreutils 호환 명령은 `src/coreutils/` 아래 `no_std` Rust 커널 내장 기능으로 제공됩니다. 명령과 옵션에 따라 호환 범위가 다르며, 프로세스 제어·심볼릭 링크·장치 노드·SELinux 컨텍스트처럼 현재 베어메탈 환경에서 제공하지 않는 기능은 지원되지 않습니다.

비어 있는 RSFS로 처음 부팅하거나 `/etc/passwd`가 없으면 첫 부팅 마법사가 root 비밀번호와 확인, 사용자 이름, 사용자 비밀번호와 확인을 입력받습니다(Tab/Enter로 필드 이동, 비밀번호는 가려지며 최소 4자). 사용자 이름은 ASCII 영숫자·`_`·`-`로 1–24자이며 영숫자로 시작해야 하고 `root`는 사용할 수 없습니다. 계정과 계정별 salt가 적용된 비밀번호 해시(SHA-256, 1024회 반복)는 `/etc/passwd`(권한 `0600`, 소유자 `root:root`)에 저장됩니다. 첫 사용자는 UID/GID 1000과 `/home/<이름>`(`0700`)으로 생성되며, 시스템은 그 사용자의 세션과 홈 폴더에서 시작합니다(UID 1000 계정이 없으면 root로 폴백). `sudo 명령 [인자...]`은 root 비밀번호로 인증한 뒤 명령 하나를 root 권한으로 실행하며, 인증 성공 후 해당 UID에 대해 15분 동안 기억합니다. `sudo su root`(또는 `sudo su`)는 지속적인 root 세션으로 전환하고, 비-root 사용자의 직접 `su root`는 거부됩니다. `su [USER]`는 계정을 전환하며, 다른 비-root 계정으로 갈 때는 대상 계정의 비밀번호가 필요하고 해당 사용자의 `/config` 설정을 다시 불러옵니다. root는 비밀번호 없이 전환할 수 있습니다. `sudo useradd [-m] [-u UID] [-g GID] 이름`은 계정을 추가합니다(root 전용; UID/GID는 1000부터 자동 배정되고 GID 기본값은 UID이며, `-m`은 `0700`의 `/home/NAME`을 생성). 새 계정은 `sudo passwd 이름`으로 비밀번호를 설정할 때까지 잠금(`!`) 상태입니다. `passwd [USER]`는 현재 계정의 비밀번호를 바꾸거나 root인 경우 임의 계정의 비밀번호를 바꿉니다. 비-root 사용자가 기존 비밀번호를 변경할 때는 현재 비밀번호를 먼저 입력해야 하며 비밀번호는 최소 4자입니다. `id [USER]`, `whoami`, `groups [USER]`, `who`, `users`, `logname`은 활성 계정을 표시하거나 로컬 계정을 조회합니다. 사용자별 설정은 `/config/<유저이름>`(`/config`는 `0755` `root:root`, 각 사용자 디렉터리는 해당 사용자 소유 `0700`, 파일은 `0600`)에 저장되며 해상도(`res`), UI 배율(`scale`, `scale [auto|50..400|0.5..4.0]`), 데스크톱 월페이퍼 프리셋(`wallpaper`), 셸 별명(`aliases`, 한 줄에 `name=command`), 셸 명령 기록(`history`), 터미널 내부 클립보드(`clipboard`)가 포함되고 부팅 및 `su` 계정 전환 시 자동으로 불러오며 대부분은 `Settings` 앱에서도 바꿀 수 있습니다. RSFS는 엔트리마다 Unix 스타일 권한 비트와 소유자/그룹 ID를 저장하며(새 파일 `0644`, 새 폴더 `0755`, 생성자 소유; 루트 디렉터리 `0755` `root:root`), 파일 작업에 소유자/그룹/기타 읽기/쓰기 비트와 디렉터리 탐색/목록/생성 검사를 적용하고 root는 이를 우회합니다. 소유자(또는 root)는 `chmod`로 권한을 바꾸고, `chown`/`chgrp`로 소유권을 바꾸는 것은 root만 가능하며 `format`/`mkfs`도 root만 실행할 수 있습니다. 이는 커널 내부의 계정 문맥이며 프로세스 격리가 아니므로 커널 코드나 디스크에 대한 보안 경계는 아닙니다.

`grep`은 기본 정규식(`.`, `*`, `^`, `$`)과 `-i`, `-v`, `-n`, `-c`, `-l`, `-F`, `-x`, `-w` 같은 일반 옵션을 지원합니다. `tr`은 바이트 범위, 변환, 삭제, 중복 압축을 지원하고 `tee`는 파이프 입력을 RSFS 파일에 쓸 수 있습니다. `join`은 키 필드로 두 파일을 결합하고 `split`은 조각을 RSFS에 쓰며 `dd`는 `if=`, `of=`, `bs=`, `count=`, `skip=`을 지원합니다.

명령 출력은 파이프로 다음 명령에 전달할 수 있습니다. 예: `cat notes.txt | sort | uniq` 또는
`echo hello world | wc`. 파일을 인자로 지정하지 않은 텍스트 명령은 파이프 입력을 읽습니다.
셸은 최대 512자 명령 줄과 따옴표 밖의 `;`를 이용한 순차 실행을 지원합니다.
셸은 RSFS 파일 리다이렉션도 지원합니다: `ls -l > out.txt`, `echo more >> out.txt`,
`wc -l < out.txt` (파이프와 함께 사용 가능: `cat a.txt | sort > sorted.txt`).
따옴표 안의 `|`, `<`, `>`는 일반 문자로 취급됩니다.

## Layout

```
Cargo.toml            # deps: uefi, x86_64, spin, linked_list_allocator, font8x8
rust-toolchain.toml   # nightly + x86_64-unknown-uefi
.cargo/config.toml    # 기본 타깃 (x86_64-unknown-uefi)
src/main.rs           # UEFI 진입점, 부팅 순서, 디스플레이 백엔드 선택, 메모리 맵, 첫 부팅 마법사, kprint/패닉
src/display.rs        # 해상도 프리셋/파서, VBE·SVGA·GOP 백엔드 선택과 런타임 전환 API
src/svga.rs           # VMware SVGA II PCI 레지스터/FIFO 드라이버, SVGA_CMD_UPDATE 프레젠테이션
src/gop.rs            # UEFI GOP 런타임 SetMode (Boot Services 유지, 펌웨어 테이블/세그먼트 스왑)
src/fb.rs             # 프레임버퍼 텍스트 콘솔 (문자 그리드, RGBX/BGRX, 스크롤백/선택) + GUI 그리기/스케일 blit + 커서, 배율 재정의, 클립보드
src/gui.rs            # 데스크톱 (상태바/공유 창/Apps 작업표시줄), 첫 부팅 계정 설정 마법사, 앱 전환·클릭·드래그·호버·리사이즈·전체화면 이벤트 루프
src/apps.rs           # 내장 앱: Paint, Clock, System Monitor, Snake + 공용 그리기 헬퍼
src/settings_app.rs   # Settings 제어 센터 (Appearance/Display/Aliases/About), 월페이퍼, 해상도, 배율, 별명 편집
src/files_app.rs      # 내장 Files 앱: RSFS 폴더 탐색·이름 변경·복사/이동/삭제
src/canvas.rs         # 오프스크린 캔버스 드로잉 프리미티브 (선/원/텍스트/블릿)
src/interrupts.rs     # GDT/TSS/IDT, PIC/PIT/PS2 키보드+마우스, 예외 IRQ 핸들러, 펌웨어 호출 후 IRQ 재무장
src/keyboard.rs       # 스캔코드 set 1 -> ASCII, 링 버퍼
src/mouse.rs          # PS/2 마우스 3바이트 패킷 디코더 -> 커서 이동
src/vmmouse.rs        # QEMU vmmouse 절대 좌표 포인터 드라이버 (sysv64 ABI)
src/rtc.rs            # CMOS RTC 읽기/설정 (UIP 확인 + 연속 스냅샷 검증, BCD/12·24시간 대응)
src/vbe.rs            # Bochs VBE DISPI 임의 해상도 런타임 전환 (VRAM/정렬 검증, 실패 시 복원)
src/cpu.rs            # CPUID 프로브 (벤더/브랜드/기능/하이퍼바이저)
src/block.rs          # 512바이트 블록 계층: UEFI Block I/O + ATA PIO + 네이티브 NVMe 백엔드, 4Kn RMW 어댑터, 진단
src/nvme.rs           # 네이티브 PCIe NVMe 폴백 (폴링 admin/I/O 큐, identify, 읽기/쓰기/플러시)
src/ata.rs            # 레거시 primary-master ATA PIO 백엔드 (LBA28 멀티섹터 PIO, 캐시 플러시)
src/rsfs.rs           # RSFS 파일 시스템 (GPT 탐색/읽기 전용 프로브/포맷/마운트, FAT/디렉터리 캐시, 경로/폴더, 권한/소유자/그룹 메타데이터, 배치 I/O, 읽기/쓰기/삭제/df/fsck)
src/config.rs         # 사용자별 /config/<user> 설정 (res/scale/wallpaper/aliases/history/clipboard, 0700/0600, su 후 재적용)
src/users.rs          # 계정, 첫 부팅 설정, salt 적용 비밀번호 해시, 현재 UID/GID, useradd/passwd/su 헬퍼
src/serial.rs         # COM1 16550 (인라인 asm in/out), 폴링 입력
src/shell.rs          # 라인 편집기(Shell::feed) + 명령 실행 (히스토리/Tab, 파이프/리다이렉션, 묶음 도움말, GUI 버튼 submit, scale/RSFS/계정 명령)
src/coreutils/mod.rs  # GNU coreutils 호환 내장 명령 디스패치 (date/echo/printf/seq/expr, id/groups/whoami, passwd/su/sudo/useradd, ...)
src/coreutils/fs.rs   # 파일/디스크 명령 (ls/cp/mv/rm/mkdir/stat/df/du/touch/truncate/...)
src/coreutils/text.rs # 텍스트 명령 (cat/head/tail/wc/sort/uniq/cut/paste/grep/tr/od/...)
src/coreutils/hash.rs # 해시/인코딩 명령 (md5sum/sha1sum/sha256sum/cksum/base32/base64)
src/coreutils/hashes.rs # extended hashes/encodings (sha224/384/512sum, b2sum, sum, basenc)
src/coreutils/extra.rs # arch, chmod/chown/chgrp/chcon, install, kill, link/ln, mkfifo/mknod, nice, numfmt, pr/...
src/coreutils/more.rs  # csplit, fmt, pr, ptx, tsort
src/allocator.rs      # 2 MiB 정적 힙
scripts/mkimg.py      # GPT + FAT32 ESP + 명시적 빈 RSFS 파티션 이미지 생성기 (외부 도구 불필요)
scripts/test_storage.py # QEMU/OVMF 스토리지 테스트 매트릭스 (ATA/UEFI NVMe/AHCI/USB, 네이티브 NVMe, 512B/4Kn, 오류, Boot Services)
scripts/mkvmware.sh   # VMware용 VMDK + VMX + 부팅 ISO 번들 생성
scripts/mkefiiso.py   # FAT16 El Torito EFI 부팅 ISO 생성기 (플랫폼 ID 패치)
build.sh / run.sh / run-gui.sh
```

## License

RustOS는 자유 소프트웨어입니다. 자유 소프트웨어 재단(FSF)이 발행한 GNU 일반 공중 라이선스(GPL) 버전 3 또는 (선택에 따라) 그 이후 버전의 조건에 따라 재배포 및/또는 수정할 수 있습니다.

전문은 [LICENSE](LICENSE)를 참고하세요(GPL-3.0-or-later). GNU coreutils 호환 명령들은 GNU coreutils(저작권 © Free Software Foundation, Inc.)의 동작과 알고리즘을 바탕으로 Rust로 구현한 것이며 동일한 라이선스로 배포됩니다.
