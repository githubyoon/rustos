# RustOS v0.3 — ein Bare-Metal-x86_64-Betriebssystem in Rust (UEFI)

[English](README.md) | [한국어](README.ko.md) | [日本語](README.ja.md) | [简体中文](README.zh-CN.md) | [Español](README.es.md) | [Français](README.fr.md) | [Deutsch](README.de.md)

> **Vibe Coding**: RustOS ist ein Vibe-Coding-Projekt — entwickelt durch konversationelle, KI-gestützte Programmierung, bei der Absicht und Anforderungen in natürlicher Sprache beschrieben und von einem KI-Agenten implementiert, getestet und iteriert werden.

RustOS wird als **UEFI-Anwendung (`EFI/BOOT/BOOTX64.EFI`)** gebaut. OVMF-/PC-UEFI-Firmware
führt sie aus und übergibt einen linearen 32bpp-Framebuffer; danach steuert der Kernel CPU,
Anzeige, Timer, Tastatur, Maus und Datenträger direkt. Drei Anzeige-Backends werden
automatisch ausgewählt:

- **Bochs VBE DISPI** (QEMU `-vga std`, Bochs, VirtualBox): programmiert beliebige
  `WxH`-Modi zur Laufzeit und beendet die Boot-Services mit `ExitBootServices()`.
- **VMware SVGA II** (VMware Workstation/ESXi, 15ad:0405): programmiert beliebige
  `WxH`-Modi über PCI-BAR0-E/A-Register und überträgt geänderte Framebuffer-Bereiche per
  `SVGA_CMD_UPDATE` auf der BAR2-Befehlswarteschlange an den Host. `ExitBootServices()` wird
  aufgerufen, daher ist es nicht auf die feste Modusliste des VMware-UEFI-GOP beschränkt.
- **UEFI GOP** (echte UEFI-Hardware außerhalb von VMs): hält die Boot-Services am Leben und
  ruft zur Laufzeit `GOP->SetMode()` der Firmware auf, um zwischen den von der Firmware
  angebotenen Modi zu wechseln.

```
UEFI (OVMF / real firmware) -> EFI/BOOT/BOOTX64.EFI (`#[entry] fn main` in src/main.rs)
   ├─ COM1 serial + 2 MiB static heap initialization
   ├─ display backend init (prefers 1280x800)
   │    ├─ Bochs VBE present: set VBE mode, then ExitBootServices()
   │    ├─ VMware SVGA II present: configure BAR0 registers + BAR2 FIFO, then ExitBootServices()
   │    └─ otherwise (real hardware): pick GOP 32bpp mode, disable watchdog,
   │         keep Boot Services alive + snapshot memory map
   ├─ custom framebuffer console + GUI desktop init + boot banner
   ├─ disable local APIC, remap 8259 PIC (0x20..0x2F)
   ├─ GDT/TSS + IDT (exception handlers, IST double-fault stack)
   ├─ PIT 100 Hz (IRQ0) + PS/2 keyboard (IRQ1) + PS/2 mouse / vmmouse (IRQ12)
   ├─ sondiert Speicher schreibgeschützt, sucht eine RSFS-Partition in der GPT und mountet sie (kein Autoformat)
   ├─ first-boot account wizard when /etc/passwd is absent (root password + first user)
   ├─ activate the first user (UID 1000, /home/<name>), or root if no user exists
   └─ GUI event loop + PS/2 keyboard / serial (COM1) shell
```

## Funktionen

- **UEFI-Boot**: wird mit dem Ziel `x86_64-unknown-uefi` und dem Crate `uefi` als einzelnes
  `BOOTX64.EFI`-Image gebaut. Kein separater Bootloader in Assembler und kein Linkerskript
  erforderlich.
- **GUI-Desktop**: ein eigener Desktop, standardmäßig direkt in einen 1280x800-Framebuffer
  gezeichnet (Fenster-, Taskleisten- und App-Layout werden bei Laufzeit-Auflösungswechseln neu
  berechnet, App-Canvases werden auf kleinen Bildschirmen automatisch herunterskaliert). Er
  verwendet ein modernes dunkles „Midnight Glass“-Theme mit abgerundeten Ecken, weichen
  Schatten und app-spezifischen Akzentfarben; integrierte Apps und der Konto-Assistent beim
  ersten Start nutzen dieselbe Palette für abgerundete Karten, Schaltflächen, Eingabefelder
  und Listen.
  - Obere Statusleiste: abgerundte RustOS-Logo/Version-Kachel, Mausmodus-Pill
    (`vmmouse abs` / `PS/2 mouse`) mit Statuspunkt und Live-CMOS-RTC-Uhr-Pill in UTC
    (jede Sekunde aktualisiert).
  - Gemeinsames Fenster-Chrome: abgerundeter Midnight-Glass-Rahmen mit weichem Schatten,
    app-farbigem Titelsymbol und abgerundeten Titelleistenschaltflächen mit Hover-Hervorhebung,
    jeweils nur eine aktive App. Ziehen der Titelleiste verschiebt das Fenster unter
    Beibehaltung von App-Zustand und Scrollback-Text; `X` schließt es und der `Apps`-Launcher
    in der Taskleiste öffnet es wieder. Erneutes Klicken auf die Schaltfläche der aktiven App
    in der Taskleiste blendet das Fenster aus und zeigt eine dezente Hinweiskarte, die auf die
    `Apps`-Schaltfläche weist. Die Titelleistenschaltflächen minimieren
    oder maximieren/wiederherstellen das Fenster; ziehen Sie die rechte untere Ecke, um seine
    Größe zu ändern. Doppelklicken auf die Titelleiste oder Ziehen nach oben, bis der Zeiger
    den oberen Bildschirmrand erreicht, schaltet den Vollbildmodus um: obere Leiste und Taskleiste
    werden ausgeblendet, das Fenster füllt den Bildschirm und die Titelleiste bleibt sichtbar,
    um per Doppelklick oder Maximieren/Wiederherstellen-Schaltfläche zu beenden; beim Verlassen
    wird die vorherige normale oder maximierte Geometrie wiederhergestellt.
  - Integrierte Apps (Öffnen und Wechsel über den `Apps`-Launcher in der Taskleiste):
    - `Terminal`: Textkonsolen-Viewport (standardmäßig 72x32 Zeichen) und Shell. Mausrad oder Bild auf/ab blättert bis zu 512 Zeilen Verlauf durch.
      Ziehen Sie über den Text, um ihn auszuwählen; `Ctrl+Shift+C` kopiert in die interne RustOS-Zwischenablage und `Ctrl+Shift+V` fügt ihn in die Shell ein.
    - `Files`: grafischer RSFS-Dateimanager. Zeigt den Pfad des aktuellen Ordners, eine Liste
      mit Ordnern zuerst (Größe/Datum) sowie Schaltflächen `Up`/`Root`/`New Folder`/`Rename`/
      `Copy`/`Cut`/`Paste`/`Delete`/`Refresh` und Seitenblättern. Klick zum Auswählen,
      Doppelklick (oder Enter) zum Betreten von Ordnern, Pfeiltasten-Navigation, Backspace
      für übergeordneten Ordner sowie `Ctrl+C`/`Ctrl+X`/`Ctrl+V`/`Ctrl+R`-Kürzel. Jede
      Änderung wird sofort in RSFS geschrieben und mit der Shell geteilt (Ordner werden per
      `Cut`/`Paste` verschoben; nur leere Ordner können gelöscht werden). Ziehen Sie eine
      Datei oder einen Ordner auf einen anderen Ordner, um ihn zu verschieben; Dateien lassen
      sich kopieren und einfügen.
    - `Paint`: Zeichnen per Mausziehen auf einer 760x420-Leinwand. 12-Farben-Palette,
      S/M/L-Pinsel, `Clear canvas` und `Save BMP...` (der Speichern-Dialog zeigt den
      aktuellen Ordner und unterstützt Betreten/Aufsteigen in Ordner, Sprung zur Wurzel,
      Seitenblättern, Ordnererstellung, Dateiauswahl und Dateinamenseingabe; das Bild wird
      als 24-Bit-BMP kodiert und in RSFS gespeichert, `.BMP` wird ohne Erweiterung angehängt,
      und während des Speicherns wird `Saving...` angezeigt). Im Dialog wählen Pfeiltasten
      Elemente aus/navigieren durch Ordner, Enter öffnet/speichert, `Ctrl+U` leert die
      Eingabe, Esc schließt, und der letzte Speicherordner wird gemerkt. Die Zeichnung bleibt
      beim App-Wechsel erhalten.
    - `Clock`: analoge Uhr (Stunden-/Minuten-/Sekundenzeiger, Skalenstriche), große digitale
      UTC-Zeit, Datum/Wochentag und Sekunden-Fortschrittsbalken. Liest die RTC und
      aktualisiert jede Sekunde.
    - `Monitor`: Übersicht über Uptime/Ticks/IRQ/Pakete/Zeigermodus/Heap/RAM/Video/CPU sowie
      Balkendiagramme der jüngsten Maus- und Tastatur-IRQ-Aktivität.
    - `Snake`: Schlangenspiel auf 24x16-Raster. Pfeiltasten/WASD zum Bewegen, `P` für Pause
      und Leertaste/Enter oder die `Restart`-Schaltfläche nach Game Over. Zeigt Punktzahl,
      Highscore und Länge.
    - `Settings`: Kontrollzentrum mit vier Seitenleisten-Registern. `Appearance` zeigt
      Live-Hintergrundvorlagen (`Midnight`, `Aurora`, `Sunset`, `Graphite`); `Display` ändert
      Auflösung (mit `Auto`-Schaltfläche für den bevorzugten Monitor-/Treiber-Modus)
      und UI-Skalierung (`Auto`, `100%`, `125%`, `150%`, `200%`) und zeigt erkannte GPU,
      bevorzugten Modus und EDID-Monitorinformationen; `Aliases` listet,
      fügt hinzu, entfernt und löscht Shell-Aliase (Enter fügt aus dem Eingabefeld hinzu);
      `About` zeigt Konto-/Sitzungsdetails und bietet `Open Terminal`, `Reset wallpaper`,
      `Reset scale`, `Reboot` und `Shutdown`. Änderungen werden unter `/config/<user>`
      gespeichert und sofort angewendet.
  - Untere Taskleiste: schwebende, abgerundete Taskleiste mit nur zwei dynamischen
    Schaltflächen — dem `Apps`-Launcher und, solange ein Fenster sichtbar ist, der Schaltfläche
    der aktiven App (mit Akzentfarbpunkt, Hover-/Klick-Hervorhebung und beleuchtetem
    Aktivzustand). `Apps` öffnet das Panel „Applications“ mit einem Raster der sieben Apps
    (`Terminal`, `Files`, `Paint`, `Clock`, `Monitor`, `Snake`, `Settings`) und einer
    `SYSTEM`-Zeile für `Help`, `Clear`, `Reboot` und `Shutdown`; `Esc` oder ein Klick außerhalb
    schließt es. Systembefehle wechseln zum Terminal und führen den Shell-Befehl aus; sie öffnen
    das Fenster auch dann wieder, wenn es geschlossen ist. Die Taskleiste ist am unteren Rand
    fixiert und behält unabhängig von der UI-Skalierung mindestens 100 % Skalierung sowie
    16-px-Beschriftungen, sodass sie selbst bei `scale 50` lesbar und anklickbar bleibt.
  - App-Frames werden in einen Offscreen-Puffer (1080x500) gerendert und auf einmal
    geblittet; beim Ziehen werden vorhandene Pixel kopiert, sodass Aktualisierungen nicht
    flackern. Unter VMware SVGA wird nur das umschließende Rechteck geänderter Pixel per
    `SVGA_CMD_UPDATE` gesendet, wodurch die Eingabe selbst bei 4K/5K reaktionsschnell bleibt.
- **RSFS-Dateisystem**: das eigene Dateisystem des OS.
  - Das Entwicklungs-Datenträgerimage enthält eine `RustOS RSFS`-Partition (32 MiB) in
    seiner GPT; der Kernel durchsucht die GPT-Einträge jedes nutzbaren Blockgeräts, um sie
    zu finden. Sie ist vollständig vom FAT32-ESP getrennt.
  - On-Disk-Layout: Superblock (`RSFS`-Magie/Version/Layout) + Blockkettentabelle
    (FAT-Rolle) + gemeinsame Verzeichniseintragstabelle (512 Einträge à 64 Byte) +
    Datenblöcke. Jeder Eintrag speichert Name/Größe/mtime/erster Datenblock (die Blockkette
    liegt in der FAT-Tabelle), Flags (`flags` bei Byte 40: Bit 0 belegt, Bit 1 Ordner), die
    ID des Elternordners (`parent` bei Byte 52, 0 für Wurzel), den Modus (`mode` bei Byte 49)
    und Eigentümer-/Gruppen-IDs (`uid` bei Byte 56, `gid` bei Byte 60) in Bytes, die im
    ursprünglichen Format reserviert waren. Flache Einträge aus bestehenden v1-Partitionen
    bleiben natürlich als reguläre Dateien mit `parent=0` und Standardmodi (`0755` Ordner,
    `0644` Dateien) kompatibel, und die Version bleibt 1. Leere Dateien, große Dateien über
    mehrere Blöcke und verschachtelte Ordner werden unterstützt.
  - Jeder Eintrag trägt Unix-artige Berechtigungsbits und Eigentümer-/Gruppen-IDs (`chmod`,
    `chown`, `chgrp`). Neue Dateien sind standardmäßig `0644`, neue Ordner `0755` und gehören
    dem Ersteller; das Wurzelverzeichnis ist `0755` `root:root` (0:0). Lese-/Schreib- und
    Verzeichnis-Such-/Listen-/Erstellprüfungen verwenden die Bits für Eigentümer/Gruppe/
    Andere, und root umgeht sie. `chmod` dürfen nur Eigentümer oder root; Eigentümerwechsel
    ist nur root möglich. `ls -l` und `stat` zeigen die gespeicherten Rechte und IDs.
    `format`/`mkfs` erfordern root.
  - Speicherschicht: `src/block.rs` stellt RSFS 512-Byte-Logiksektoren über drei Backends
    bereit: UEFI Block I/O (firmware-exponierte NVMe-, SATA/AHCI- und USB-Massenspeicher),
    Legacy-ATA-PIO des primären Masters (LBA28-Multisektor `REP INSW/OUTSW`, für QEMU/IDE
    und Pfade, die Boot Services beenden) sowie einen pollenden nativen PCIe-NVMe-Fallback
    (`src/nvme.rs`) für Controller, die die Firmware nicht als nutzbares Block I/O
    exponiert. Logische Blockgrößen von 512, 2Kn und 4Kn werden über einen 512-Byte-Adapter
    unterstützt; 4Kn-Medien nutzen für Teilblock-Aktualisierungen Lesen-Ändern-Schreiben,
    ohne das RSFS-v1-Layout zu ändern. Schreibgeschützte Medien, Wechselmedien-Änderungen,
    Schreibcache-Flush und E/A-Fehler werden erkannt und gemeldet. UEFI Block I/O hält Boot
    Services aktiv und wird nach `ExitBootServices()` nie aufgerufen; natives ATA und der
    native NVMe-Fallback bleiben auf Pfaden verfügbar, die Boot Services beenden. Der native
    NVMe-Treiber unterstützt pro Controller einen aktiven Namensraum und eine pollende
    E/A-Warteschlange, eine 4-KiB-Controllerseitengröße und ein 8-KiB-DMA-Fenster; MSI/MSI-X,
    IOMMU-Mapping sowie Hot-Remove-/Reset-Wiederherstellung werden nicht unterstützt.
    Zur Laufzeit hinzugefügte Controller findet `storage rescan`, sofern die übergeordnete
    Brücke ein freies Speicherfenster besitzt. Controller, die bereits über
    Firmware-Block-I/O nutzbar sind, bleiben der Firmware überlassen. Native
    AHCI-/SCSI-/USB-Controllertreiber sind nicht implementiert; diese
    Geräte sind daher weiterhin auf Firmware-UEFI-Block-I/O angewiesen. Als Testhilfe kann
    mit `./build.sh --features force-native-nvme` der native Fallback trainiert werden.
    USB-Eingaben unterstützen von der Firmware exponierte HID-Boot-Tastaturen und -Mäuse
    durch synchrones Polling über `EFI_USB_IO_PROTOCOL`, solange Boot Services aktiv sind.
    Dieser Pfad ist experimentell und hängt von der USB-Controller- und
    HID-Protokollimplementierung der Firmware ab.
  - Cacht die Verzeichniseintragstabelle (32 KiB) und die FAT im Speicher, sodass
    `ls`/`stat`/`cat`-Abfragen den Datenträger nicht berühren; Datei-Lese-/Schreib-/Kopier-
    zugriffe übertragen zusammenhängende Blöcke in Multisektor-Batches. Formatieren/Mounten/
    FAT-Flush bündeln ebenfalls zusammenhängende Sektoren, und `df` verfolgt belegte Blöcke
    inkrementell. Speichern/Kopieren einer 1-MiB-`DRAW.BMP` dauert nur einige zehn
    Millisekunden.
  - Beim Boot sondiert RustOS den Speicher schreibgeschützt, durchsucht die GPT jedes
    Geräts und mountet zuerst ein gültiges RSFS-Volume der Boot-Platte (sonst ein anderes
    gültiges RSFS-Volume). Der QEMU-Image-Builder (`scripts/mkimg.py`) erstellt seine leere
    RSFS-Partition explizit; ein leeres oder unbekanntes physisches Volume bleibt unverändert
    und erfordert vor der ersten Nutzung ein explizites `format`/`mkfs` durch root. Das
    Neuerstellen des Images mit `./build.sh` erhält die bestehende RSFS-Partition.
  - Pfade verwenden `/`, unterstützen absolut (`/a/b`) und relativ (`a/b`), `.`/`..` sowie
    führende/doppelte `/`, bis 127 Byte. Jeder Name hat höchstens 32 Byte; Leerraum, `/`,
    `\`, Steuerzeichen und `.`/`..`-Namen werden abgelehnt.
  - In der Shell lassen sich Dateien/Ordner mit `ls`, `cd`, `pwd`, `mkdir`, `rmdir`, `cat`,
    `save`, `append`, `rm`, `touch`, `cp`, `mv`, `stat`, `df`, `fsck` und `format` (`mkfs`)
    verwalten, oder man nutzt die GUI-App `Files` zum Durchsuchen, Erstellen von Ordnern,
    Umbenennen, Kopieren/Verschieben und Löschen, oder den `Save BMP...`-Dialog von Paint,
    um einen Ordner zu wählen/erstellen und unter einem Namen zu speichern. Ist das Ziel von
    `cp`/`mv` ein bestehender Ordner, bleibt der ursprüngliche Name darin erhalten; nur leere
    Ordner können per `rmdir` entfernt werden (Wurzel, aktueller Ordner und seine Vorfahren
    sind geschützt; `mv` verweigert das Verschieben eines Ordners in sich selbst oder einen
    Nachfahren). Beim Überschreiben einer bestehenden Datei mit `save` wird zuerst
    `Overwrite? [y/N]` gefragt.
- **Auflösungswechsel**: zur Laufzeit mit Shell-`res WxH` (Alias `resolution`), wobei der
  App-Zustand erhalten bleibt, Fenster-/Taskleisten-/Terminal-Layout neu gezeichnet und
  Paint-Canvas sowie App-Ansichten skaliert werden.
  - **Automatische Startauflösung**: Beim Start erkennt RustOS den PCI-
    Display-Controller schreibgeschützt, bewertet alle UEFI-GOP-Handles
    (unterstütztes EDID-Timing → EDID-Metadaten → primäre Konsole → nutzbarer
    32bpp-Modus → größere Fläche), liest native Auflösung, Hersteller-ID,
    Produktcode und Monitornamen aus `EdidActive`/`EdidDiscovered`, übernimmt
    andernfalls den aktiven GOP-Modus der Firmware und fällt nur auf `1280x800`
    zurück, wenn beides nicht passt (bei Bochs VBE wird die Breite auf ein
    Vielfaches von 8 abgerundet). Manuelle Werte in `/config/<user>/res` werden
    weiterhin angewendet.
  - `res` (ohne Argument): zeigt aktuelle Auflösung, Backend, Auto-/Manuell-
    Status, bevorzugten Modus, PCI-GPU/Anzahl der GOP-Handles, EDID-Monitorinfos
    und verfügbare Modi.
  - `res auto` (`res reset`): löscht die manuelle Überschreibung und kehrt zum
    bevorzugten Monitor-/Treiber-Modus zurück.
  - **34 Voreinstellungen**: 640x480, 720x480, 720x576, 800x600, 832x624, 960x540, 960x640,
    1024x600, 1024x768, 1152x864, 1280x720, 1280x768, 1280x800, 1280x960, 1280x1024,
    1360x768, 1366x768, 1400x1050, 1440x900, 1600x900, 1600x1200, 1680x1050, 1920x1080,
    1920x1200, 1920x1440, 2048x1152, 2048x1536, 2560x1080, 2560x1440, 2560x1600,
    3440x1440, 3840x2160, 4096x2160, 5120x2880.
  - **Benutzerdefinierte Auflösungen**: beliebiges `WxH` im Bereich 640x480..8192x8192, z. B.
    `res 1232x776`.
  - **Bochs-VBE-Pfad**: `W` muss ein Vielfaches von 8 sein und der 32bpp-Framebuffer muss in
    den Videospeicher passen (64 MiB in den Startskripten); Modi wie 1366x768, deren Breite
    kein Vielfaches von 8 ist, erzeugen einen klaren Fehler, weil QEMU VBE die Breite auf
    Vielfache von 8 kürzt (stattdessen `1360x768` oder GOP-`1366x768` verwenden). 64 MiB
    unterstützen bis 5120x2880.
  - **VMware-SVGA-Pfad**: programmiert direkt die Legacy-E/A-Register BAR0 des PCI 15ad:0405
    (SVGA II) `SVGA_REG_ENABLE`, `SVGA_REG_WIDTH/HEIGHT` und `PITCHLOCK`. Nach Initialisierung
    der BAR2-FIFO kann jeder lineare 32bpp-Modus sofort umgeschaltet werden, der in 64 MiB
    VRAM passt und die Grenzen `svga.maxWidth`/`maxHeight` einhält, einschließlich aller 34
    Voreinstellungen und beliebiger `WxH` wie 1366x768 oder 5120x2880. Da der VMware-Host den
    VRAM nicht kontinuierlich scannt, werden nach dem Zeichnen des Framebuffers die
    `SVGA_CMD_UPDATE`-Befehle der geänderten Bereiche eingereiht und mit `SVGA_REG_SYNC`
    übermittelt. SVGA3-Varianten, deren FIFO auf GMR basiert, werden nicht erzwungen; sie
    fallen auf UEFI GOP zurück.
  - **UEFI-GOP-Pfad (echte Hardware)**: nur von der Firmware gemeldete lineare 32bpp-Modi
    RGBX/BGRX können gewählt werden; `res` listet die tatsächlich verfügbaren Modi. Da die
    Boot Services aktiv bleiben, funktioniert `SetMode` zur Laufzeit, was nach
    `ExitBootServices` unmöglich wäre. Rund um Laufzeitaufrufe werden die ursprünglichen
    GDTR/IDTR und Segmentselektoren der Firmware wiederhergestellt und danach GDT/IDT/
    Segmente des Kernels zurückgesetzt. Da Firmware-`SetMode` PIC/PIT/APIC stören kann,
    werden Timer/IRQs nach dem Aufruf neu scharfgeschaltet.
  - Bei kleinen Auflösungen (640x480, 800x600 usw.) werden Glyphen verkleinert, und über
    1280x800 werden Fenster, obere Leiste, Taskleiste, Bitmap-Schrift, Mauszeiger und die feste
    1080x500-App-Leinwand proportional nach `min(w / 1280, h / 800)` mit einer Untergrenze von
    100 % vergrößert (mit inverser Mauskoordinatenabbildung und ganzzahliger Schrift-/
    Zeigerskalierung, begrenzt auf die Taskleistenbreite), sodass Files/Paint/Clock/Monitor/
    Snake von 640x480 bis 4K/5K nutzbar bleiben. Die Taskleiste selbst schrumpft nie unter
    100 % und verwendet mindestens 16 px große Beschriftungen; eine verringerte UI-Skalierung
    (einschließlich `scale 50`) kann sie daher weder vom Bildschirm schieben noch unklickbar
    machen; das Applications-Panel wird ebenfalls verkleinert, um auf kleinere Displays zu
    passen.
  - **UI-Skalierungsbefehl**: `scale` zeigt die effektive Skalierung (automatisch oder
    manuell), die Auflösung und die Schrift-/Zeigerfaktoren; `scale 150`, `scale 1.5` oder
    `scale 200%` setzt eine manuelle Skalierung im Bereich 50–400 % (0.5–4.0), und
    `scale auto` (`scale reset`) stellt die automatische Skalierung wieder her. Die Einstellung
    wird pro Benutzer in `/config/<user>/scale` gespeichert und beim Start sowie nach `su`
    neu geladen.
  - Um den GOP-Pfad ohne echte Hardware zu prüfen, mit `./build.sh --features force-gop`
    bauen; selbst in QEMU wird dabei VBE übersprungen und der UEFI-GOP-Laufzeitmoduswechsel
    verwendet.
- **Uhreinstellung**: setzt die CMOS-RTC direkt mit `date set YYYY-MM-DD HH:MM:SS` oder
  `settime` (nur `HH:MM:SS` behält das Datum); prüft die aktuelle UTC mit `date`/`time`. Die
  Anzeigeuhr des OS (Statusleiste/Clock-App/`date`/RSFS-Zeitstempel) ist gegenüber der
  Hardware-RTC um `CLOCK_OFFSET_SECS` in `src/rtc.rs` versetzt, derzeit `-60` Sekunden (eine
  Minute nach). `date set` schreibt die RTC so, dass die eingegebene Zeit unter der
  angezeigten (versetzten) Uhr erscheint.
- **Eigene Konsole**: zeichnet eine Bitmap-Schrift (8x8, 2x-Skalierung) direkt in den
  linearen 32bpp-UEFI-GOP-Framebuffer (behandelt RGBX/BGRX automatisch). Behält ein
  Zeichenraster, sodass Text nach Fensterverschieben/-ausblenden sauber neu gezeichnet wird.
  Unterstützt Scrollen, Backspace und Zeilenumbruch.
- **Maus**: PS/2-Maus (IRQ12)-3-Byte-Paketdecoder + QEMU-`vmmouse`-Absolutkoordinatenmodus +
  in den Framebuffer direkt gezeichneter Software-Pfeilcursor (Pixel speichern/wiederherstellen).
  Fällt automatisch auf relative PS/2-Bewegung zurück, wenn `vmmouse` fehlt; beide Pfade
  steuern GUI-Klicks/Ziehen über denselben Zustand `mouse::BUTTONS`.
- **Performance-Optimierungen**: Release-Builds verwenden `opt-level=3` + Fat LTO +
  `codegen-units=1`. Framebuffer-Glyphen kopieren Scanline-Puffer zeilenweise
  (`rep movsd`/`rep stosd`), App-Canvas-Text wird in Läufen geschrieben, und der skalierte
  Blit nutzt Festkomma-Schritte, um Ganzzahldivision zu vermeiden. Die Ereignisschleife
  zeichnet den Cursor nur bei ausstehender Mausbewegung neu, sodass der Leerlauf keine
  Host-Anzeigeaktualisierungen verursacht.
- **Eigene Interrupts**: GDT/TSS (Double-Fault-IST), IDT, alle x86-Ausnahmehandler und
  Behandlung von Spurious-IRQs.
- **Timer**: PIT mit 100 Hz erhöht `ticks`; `uptime` zeigt die Zeit seit dem Boot.
- **Tastatur**: PS/2-i8042-Initialisierung (IRQ1 + set2→set1-Übersetzung + Scanning
  aktiviert), US-Layout, Umschalt/Feststelltaste, Backspace, Strg+C (linke/rechte Strg) sowie
  Ziffernblock-Enter/Slash.
- **Shell-Bearbeitung**: ↑/↓-Befehlshistorie (16 Einträge, inklusive seriell `ESC[A/B`),
  Tab-Befehlsvervollständigung.
- **Shell-Aliase**: persistente Aliase mit `alias name=befehl` (oder `alias name befehl`)
  definieren, mit `alias [NAME]` auflisten/anzeigen und mit `unalias NAME...` oder
  `unalias -a` entfernen. Aliase werden an Befehlspositionen (Zeilenanfang und nach `;` oder
  `|`) expandiert, folgen verketteten Aliasen mit Schleifenschutz, behalten nachfolgende
  Argumente und werden bei Tab vervollständigt. Sie werden pro Benutzer in
  `/config/<user>/aliases` gespeichert und beim Start sowie nach `su` geladen.
- **Zwei Eingabewege**: PS/2-Tastatur und COM1-Serie.
- **Hardware-Sonden**: `cpu` (CPUID), `disk`/`storage [list|rescan|select N]`
  (Blockgeräte, Backend/Bus, Sektorgröße, Kapazität, Boot-/Datenrolle, Überspringungsgründe
  und RSFS-Auswahl), `date` (CMOS-RTC UTC), `memmap` (detaillierte UEFI-Speicherkarte).
  Die RTC prüft vor/nach dem
  Lesen das Update-in-Progress-Flag (UIP) und akzeptiert nur zwei aufeinanderfolgende
  übereinstimmende Momentaufnahmen, wodurch einmalige Fehllesungen an Minuten-/Sekunden-
  grenzen vermieden werden.
- **Heap-Allocator**: 2-MiB-BSS-Heap (`linked_list_allocator`).
- **Panic-Bildschirm**: gibt die Panic-Meldung auf Bildschirm und Serie aus und hält dann an.
- **Energieverwaltung**: `reboot` (ACPI 0xCF9 + 8042-Reset, Triple-Fault-Fallback),
  `shutdown` / `shutdown -now` (ACPI S5).

## Voraussetzungen

- Rust **nightly** (nutzt `abi_x86_interrupt`) + Ziel `x86_64-unknown-uefi` (wird
  automatisch durch `rust-toolchain.toml` gewählt)
- `qemu-system-x86_64` und `edk2-ovmf` (OVMF-UEFI-Firmware), `python3`
  - Arch: `sudo pacman -S qemu-system-x86 edk2-ovmf python`

## Build

```sh
./build.sh            # Dev-Build (Standardoptimierung opt-level = 2)
./build.sh --release  # Release-Build
# -> target/esp/EFI/BOOT/BOOTX64.EFI
# -> target/rustos-efi.img  (GPT + FAT32 ESP + RSFS partition, 67 MiB)
```

Speichertests (QEMU/OVMF-Matrix): `python3 scripts/test_storage.py [TEST ...]`
— `python3 scripts/test_storage.py --list` listet die Fälle auf. Die Fälle
`native_nvme_512`, `native_nvme_4kn` und `native_nvme_hotplug` bauen ein
separates Debug-EFI mit `--features force-native-nvme` (oder verwenden
`RUSTOS_NATIVE_NVME_EFI`) und prüfen den nativen Fallback nach
`ExitBootServices()` einschließlich Hotplug-Erkennung über `storage rescan`.

### VMware-Paket / UEFI-Boot-ISO

```sh
./build.sh --release
./scripts/mkvmware.sh
# -> target/vmware/RustOS/RustOS.vmx   (VMware Workstation UEFI VM)
# -> target/vmware/RustOS/RustOS.vmdk  (IDE monolithicSparse disk)
# -> target/rustos.iso                (UEFI El Torito boot ISO)
# -> target/vmware/RustOS/RustOS.iso   (ISO copy)
```

- `scripts/mkvmware.sh` konvertiert `target/rustos-efi.img` mit `qemu-img` in eine VMDK mit
  `adapter_type=ide` und schreibt die VMX. Das Paket hängt die VMDK an `ide0:0`, weil dieser
  Pfad mit dem Legacy-ATA-PIO-Backend funktioniert, ohne auf UEFI Block I/O oder den Erhalt
  der Boot Services angewiesen zu sein. Die VMware-Firmware kann SATA-, NVMe- oder SCSI-
  Datenträger je nach virtuellem Controller und Firmwareversion auch über UEFI Block I/O
  bereitstellen, dieser Pfad ist jedoch firmwareabhängig und für dieses Paket nicht
  verifiziert; wird kein Datenträger erkannt, prüfen Sie `disk`/`storage` und hängen Sie ihn
  an `ide0:0`. Ein nativer NVMe-Fallback für nicht von der Firmware exponierte Controller
  ist vorhanden, VMware-NVMe ist jedoch nicht verifiziert und native AHCI-/SCSI-Treiber
  sind nicht implementiert.
- `scripts/mkefiiso.py` baut ein 4-MiB-FAT16-El-Torito-Bootimage mit `EFI/BOOT/BOOTX64.EFI`
  und erstellt die ISO über das mitgelieferte `mkisofs` von VMware (oder das
  System-`mkisofs`/`genisoimage`/`xorriso`) und patcht dann die El-Torito-Plattform-ID auf
  EFI (`0xEF`). Die ISO hat keine RSFS-Partition, daher gibt der Boot
  `[warn] RSFS: RSFS is not mounted` aus und Dateibefehle sind nicht verfügbar, während Shell
  und GUI-Desktop normal funktionieren.
- **Verwendung mit VMware Workstation**: `target/vmware/RustOS/RustOS.vmx` öffnen und
  einschalten (`vmrun start target/vmware/RustOS/RustOS.vmx gui`). Firmware ist UEFI,
  Speicher 512 MiB, Datenträger IDE-VMDK, VRAM 64 MiB, `svga.maxWidth=5120` /
  `svga.maxHeight=2880`; das serielle Log geht in `serial.log` im VM-Ordner. Der Start mit
  nativem VMware-SVGA-II-Backend unterstützt alle 34 Voreinstellungen und benutzerdefinierte
  `res WxH` auch nach `ExitBootServices` (einschließlich 1366x768, 3840x2160 und 5120x2880).
  In einer Testumgebung (Workstation 26) wurden VNC-/Host-Anzeige, Vollbild-Aktualisierung
  nach Moduswechsel, vmmouse-Klick/Ziehen, Ordnererstellung/-navigation/Dateinamenseingabe im
  Paint-Speicherdialog sowie das skalierte 640x480-Layout verifiziert.
- **Nur vom ISO booten**: beim Erstellen einer neuen VM in VMware Firmware auf UEFI setzen
  und `target/rustos.iso` (oder die `RustOS.iso` aus dem Paket) an CD/DVD anhängen. Ohne
  separaten Datenträger warnt RSFS, und Shell/GUI starten ohne persistenten Dateispeicher;
  für persistente Dateien die VMDK/VMX nutzen.
- **Headless/VNC**: VNC ist in der Standard-VMX deaktiviert. Um den Bildschirm per VNC zu
  sehen, `RemoteDisplay.vnc.enabled = "TRUE"` und `RemoteDisplay.vnc.port = "5901"` zur VMX
  hinzufügen.

## Ausführen

```sh
./run.sh       # headless: serial console attached to the terminal
./run-gui.sh   # GUI window (1280x800 desktop, serial also attached to terminal)
```

`run.sh` / `run-gui.sh` finden die System-`OVMF_CODE` / `OVMF_VARS` und booten
`target/rustos-efi.img` mit `-machine pc` + `-vga std` + `-global VGA.vgamem_mb=64`
(64 MiB Videospeicher unterstützen bis 5120x2880). `run-gui.sh` öffnet ein GTK-Fenster unter
X11/XWayland (`GDK_BACKEND=x11`); vmmouse liefert den Host-Zeiger als Absolutkoordinaten,
daher ist kein Pointer-Grab nötig. `-display gtk,show-menubar=off,zoom-to-fit=off` und
`GDK_SCALE=1`/`GDK_DPI_SCALE=1` deaktivieren Menüleiste und Host-Skalierung, sodass eine
Auflösung, die auf den Host-Monitor passt (z. B. 1920x1080), pixelgenau 1:1 mit der
GTK-Fenstergröße und dem Gast-Framebuffer übereinstimmt. Auflösungen größer als der
Host-Monitor lassen sich im Gast weiterhin korrekt umschalten, aber ein Teil des Fensters
kann außerhalb des Bildschirms liegen. Im GUI-Modus gelangen sowohl PS/2-Tastatur als auch
serielle Eingabe in dieselbe Shell.

## Shell-Befehle

| Befehl | Beschreibung |
|---|---|
| `help [TOPIC]` | Gruppierte Hilfe (`all`, `shell`, `files`, `text`, `system`, `users` oder `COMMAND`; zusätzlich `pipes`, `redirect`, `terminal`) |
| `clear` | Bildschirm leeren |
| `echo TXT` | TXT ausgeben (`-n`, `-e`, `-E` unterstützt) |
| `info` | System-/CPU-/Framebuffer-/Maus-/Interrupt-Info |
| `mem` | UEFI-Speicherkarten-Übersicht |
| `memmap` | Detaillierte UEFI-Speicherkarte (Basis/Seiten/Größe/Typ) |
| `cpu` | CPUID-Hersteller/Marke/Familie/Modell/Funktionen/Hypervisor |
| `disk` | Blockgerätediagnose anzeigen (Backend/Bus, Modell, Kapazität, Blockgröße, Rolle, Überspringungs-/RSFS-Status) |
| `storage [list\|rescan\|select N]` | Speicherbericht anzeigen, nach Wechselmedienwechsel neu einlesen oder Gerät N auswählen |
| `date` | Aktuelle CMOS-RTC-Zeit (UTC) |
| `date set YYYY-MM-DD HH:MM:SS` | CMOS-RTC-Zeit setzen (nur `HH:MM:SS` erlaubt) |
| `settime YYYY-MM-DD HH:MM:SS` | Uhr setzen (wie `date set`) |
| `time` | Alias für `date` |
| `res` | Aktuelle Auflösung, Auto-/Manuell-Status, bevorzugten Modus und unterstützte Modi anzeigen |
| `res auto` | Bevorzugtem Monitor-/Treiber-Modus folgen (löscht `/config/<user>/res`; Alias `res reset`) |
| `res WxH` | Auflösung zur Laufzeit umschalten (34 Voreinstellungen oder benutzerdefiniert 640x480..8192x8192) |
| `resolution WxH` | Alias für `res` |
| `scale [PCT\|auto\|reset]` | UI-Skalierung anzeigen/überschreiben (`auto`/`reset`, `50..400`, `0.5..4.0` oder `150%`; in `/config/<user>/scale` gespeichert) |
| `alias [NAME[=VALUE]]` | Aliase auflisten, `NAME` anzeigen oder persistenten Alias definieren/ersetzen (auch `alias NAME VALUE`; in `/config/<user>/aliases` gespeichert, bis zu 64 Aliase) |
| `unalias NAME...` | Einen oder mehrere Aliase entfernen (`-a` löscht alle; in `/config/<user>/aliases` gespeichert) |
| `ls [OPTION...] [PATH...]` | RSFS-Ordner auflisten (Standard: aktueller Ordner; `-l` zeigt Rechte/Eigentümer/Gruppe/Größe/Datum, dazu `-a`, `-h`, `-R`, `-F`, ...) |
| `cd PATH` | Aktuellen Ordner wechseln (`.`/`..`/absolute/relative Pfade) |
| `pwd` | Absoluten Pfad des aktuellen Ordners ausgeben |
| `mkdir [-p] PATH...` | Ordner erstellen (`-p` erstellt auch fehlende Eltern; mehrere Pfade erlaubt) |
| `rmdir PATH...` | Leere Ordner löschen (`-p` löscht auch Eltern; Wurzel, aktueller Ordner und Vorfahren abgelehnt) |
| `cat [PATH...]` | RSFS-Dateien ausgeben (ohne Dateioperand wird Pipeline-/Umleitungseingabe gelesen) |
| `save PATH TEXT...` | Textdatei in RSFS erstellen (fragt vor Überschreiben) |
| `append PATH TEXT...` | Text an RSFS-Datei anhängen |
| `rm PATH...` | RSFS-Dateien löschen (`-r` löscht Ordner rekursiv und schützt Wurzel/aktuellen Ordner/Vorfahren; `-f` ignoriert fehlende Dateien) |
| `touch PATH...` | Leere Dateien erstellen, falls fehlend; bestehende erhalten neuen Zeitstempel (`-c` überspringt Erstellen) |
| `cp [OPTION...] SRC... DST` | RSFS-Dateien kopieren (`-r`/`-R`/`-a` kopieren Ordner, `-p` erhält Modus/Eigentümer, `-n` überschreibt nicht; DST Ordner = hineinkopieren; Datei = überschreiben) |
| `mv [OPTION...] SRC... DST` | RSFS-Dateien oder -Ordner umbenennen/verschieben (`-n`, `-v`; DST Ordner = hineinverschieben; Ordner nicht in sich selbst/Nachfahren) |
| `stat [OPTION...] PATH...` | RSFS-Eintragsmetadaten anzeigen (Typ/Größe/Blöcke/Modus/Eigentümer/Gruppe/mtime; `-c FORMAT` für eigene Ausgabe) |
| `df` | RSFS-Nutzung anzeigen (standardmäßig 1K-Blöcke; `-h`, `-m`; auf `/` gemountet) |
| `fsck` | RSFS-Integritätsprüfung (Ketten/Größen/Leaks/Kreuzverweise/Ordnereltern) |
| `format` | RSFS formatieren (nur root; löscht alle Dateien) |
| `mkfs` | Alias für `format` (nur root) |
| `ticks` | Timer-Ticks seit dem Boot |
| `uptime` | Zeit seit dem Boot |
| `sleep N...` | Anhand der PIT-Ticks warten (`s`/`m`/`h`/`d`-Suffixe und Dezimalzahlen, insgesamt max. 60 s, mit `hlt` im Leerlauf) |
| `history` | Befehlshistorie anzeigen (16 Einträge; ↑/↓ ruft sie auf) |
| `sudo COMMAND...` | Mit root-Passwort authentifizieren und einen Befehl als root ausführen (15-Minuten-Cache pro UID; `sudo su root` behält eine root-Sitzung) |
| `su [USER]` | Konto wechseln (anderes Nicht-root-Konto erfordert dessen Passwort; direktes `su root` für Nicht-root abgelehnt; lädt `/config` neu) |
| `useradd [-m] [-u UID] [-g GID] NAME` | Gesperrtes Konto anlegen (nur root; `-m` erstellt `/home/NAME`) |
| `passwd [USER]` | Eigenes Passwort ändern (root kann jedes Konto ändern; Nicht-root muss das aktuelle eingeben) |
| `id [USER]` / `whoami` / `groups [USER]` | Konto-IDs, Benutzername oder Gruppe anzeigen |
| `reboot` | Neustart (ACPI/8042-Reset, Triple-Fault-Fallback) |
| `shutdown` / `shutdown -now` | Ausschalten über ACPI S5 |
| `halt` | CPU anhalten |
| `crash` | Kernel-Panic auslösen (Demo) |

Die Shell bietet außerdem GNU-coreutils-kompatible Befehle. Bestehende Shell-Befehle mit
gleichem Namen — `cat`, `cp`, `date`, `df`, `echo`, `ls`, `mkdir`, `mv`, `pwd`, `rm`,
`rmdir`, `sleep`, `stat`, `time`, `touch`, `uptime` — laufen über die coreutils-Implementierungen.

```text
`[`, `arch`, `b2sum`, `base32`, `base64`, `basename`, `basenc`, `cat`,
`chcon`, `chgrp`, `chmod`, `chown`, `chroot`, `cksum`, `cmp`, `comm`, `cp`,
`csplit`, `cut`, `date`, `dd`, `df`, `dir`, `dircolors`, `dirname`, `du`,
`echo`, `env`, `expand`, `expr`, `factor`, `false`, `fmt`, `fold`, `grep`,
`groups`, `head`, `hostid`, `hostname`, `id`, `install`, `join`, `kill`,
`link`, `ln`, `logname`, `ls`, `md5sum`, `mkdir`, `mkfifo`, `mknod`,
`mktemp`, `mv`, `nice`, `nl`, `nohup`, `nproc`, `numfmt`, `od`, `paste`,
`pathchk`, `pinky`, `pr`, `printenv`, `printf`, `ptx`, `pwd`, `readlink`,
`realpath`, `rm`, `rmdir`, `runcon`, `seq`, `sha1sum`, `sha224sum`,
`sha256sum`, `sha384sum`, `sha512sum`, `shred`, `shuf`, `sleep`, `sort`,
`split`, `stat`, `stdbuf`, `stty`, `su`, `sudo`, `sum`, `sync`, `tac`, `tail`, `tee`,
`test`, `time`, `timeout`, `touch`, `tr`, `true`, `truncate`, `tsort`,
`tty`, `uname`, `unexpand`, `uniq`, `unlink`, `uptime`, `useradd`, `users`, `vdir`,
`wc`, `who`, `whoami`, `yes`.
```

GNU-coreutils-kompatible Befehle sind als integrierter `no_std`-Rust-Kernelcode unter `src/coreutils/` enthalten. Der Kompatibilitätsumfang unterscheidet sich je nach Befehl und Option. Funktionen, die die Bare-Metal-Umgebung nicht bereitstellt, etwa Prozesssteuerung, symbolische Links, Gerätedateien und SELinux-Kontexte, sind nicht verfügbar.

Beim ersten Start mit einem leeren RSFS-Datenträger oder wenn `/etc/passwd` fehlt, fragt der Einrichtungsdialog nach root-Passwort und Bestätigung, einem Benutzernamen sowie Benutzerpasswort und Bestätigung (Tab/Enter wechselt zwischen Feldern; Passwörter werden verdeckt und müssen mindestens 4 Zeichen lang sein). Der Benutzername besteht aus 1–24 ASCII-Zeichen (Buchstaben, Ziffern, `_` oder `-`), muss mit Buchstabe oder Ziffer beginnen und darf nicht `root` sein. Konten und kontobezogene gesalzene Passwort-Hashes (SHA-256 mit 1024 Iterationen) liegen in `/etc/passwd` (Modus `0600`, Eigentümer `root:root`). Der erste Benutzer wird mit UID/GID 1000 und `/home/<name>` (`0700`) angelegt, und das System startet in dessen Sitzung und Home-Ordner (oder als root, falls kein UID-1000-Konto existiert). `sudo BEFEHL [ARGS...]` authentifiziert mit dem root-Passwort und führt einen Befehl als root aus; eine erfolgreiche Anmeldung wird für diese UID 15 Minuten gespeichert. `sudo su root` (oder `sudo su`) öffnet eine dauerhafte root-Sitzung, während direktes `su root` für Nicht-root-Benutzer verweigert wird. `su [USER]` wechselt das Konto, verlangt beim Wechsel zu einem anderen Nicht-root-Konto dessen Passwort und lädt die `/config`-Einstellungen dieses Benutzers neu; root kann ohne Passwort wechseln. Konten werden mit `sudo useradd [-m] [-u UID] [-g GID] NAME` angelegt (nur root; UID/GID werden ab 1000 automatisch vergeben, GID entspricht standardmäßig der UID, `-m` erstellt `/home/NAME` mit Modus `0700`); neue Konten sind gesperrt (`!`), bis mit `sudo passwd NAME` ein Passwort gesetzt wird. `passwd [USER]` ändert das eigene Passwort oder als root das jedes Kontos; ein Nicht-root-Benutzer muss beim Ändern eines bestehenden Passworts zuerst das aktuelle eingeben, und Passwörter müssen mindestens 4 Zeichen lang sein. `id [USER]`, `whoami`, `groups [USER]`, `who`, `users` und `logname` zeigen das aktive Konto oder schlagen ein lokales Konto nach. Benutzereinstellungen liegen unter `/config/<benutzername>` (`/config` ist `0755` `root:root`, jedes Benutzerverzeichnis gehört dem Benutzer mit `0700`, Dateien haben `0600`), darunter Auflösung (`res`), UI-Skalierung (`scale`, `scale [auto|50..400|0.5..4.0]`), Desktop-Hintergrund (`wallpaper`), Shell-Aliase (`aliases`, eine `name=command`-Zeile pro Alias), Shell-Verlauf (`history`) und interne Terminal-Zwischenablage (`clipboard`); sie werden beim Start und nach `su` geladen, und die meisten lassen sich auch in der App `Settings` ändern. RSFS speichert pro Eintrag Unix-artige Berechtigungsbits und Eigentümer-/Gruppen-IDs (neue Dateien `0644`, neue Ordner `0755`, Eigentum des Erstellers; Wurzelverzeichnis `0755` `root:root`), setzt Lese-/Schreibbits für Eigentümer/Gruppe/Andere sowie Verzeichnis-Such-/Listen-/Erstellprüfungen bei Dateioperationen durch und lässt root diese Prüfungen umgehen. Eigentümer (oder root) können den Modus mit `chmod` ändern; nur root kann die Eigentümerschaft mit `chown`/`chgrp` ändern; `format`/`mkfs` erfordern ebenfalls root. Das ist ein Konto-Kontext im Kernel ohne Prozessisolation und keine Sicherheitsgrenze gegenüber Kernel-Code oder physischem Datenträgerzugriff.

`grep` unterstützt grundlegende reguläre Ausdrücke (`.`, `*`, `^`, `$`) und gängige
Optionen wie `-i`, `-v`, `-n`, `-c`, `-l`, `-F`, `-x` und `-w`. `tr` unterstützt
Byte-Bereiche, Übersetzung, Löschen und Zusammenziehen; `tee` schreibt Pipeline-Eingaben in
RSFS-Dateien. `join` kombiniert zwei Dateien über ein Schlüsselfeld, `split` schreibt
Teilstücke in RSFS, und `dd` unterstützt `if=`, `of=`, `bs=`, `count=` und `skip=`.

Befehlsausgaben können per Pipeline an den nächsten Befehl weitergegeben werden:
`cat notes.txt | sort | uniq` oder `echo hello world | wc`. Textbefehle ohne Dateioperand
lesen Pipeline-Eingaben. Die Shell unterstützt außerdem RSFS-Umleitungen: `ls -l > out.txt`,
`echo more >> out.txt`, `wc -l < out.txt` (auch mit Pipelines nutzbar:
`cat a.txt | sort > sorted.txt`). `|`, `<` und `>` in Anführungszeichen werden als normale
Zeichen behandelt.

## Aufbau

```
Cargo.toml            # deps: uefi, x86_64, spin, linked_list_allocator, font8x8
rust-toolchain.toml   # nightly + x86_64-unknown-uefi
.cargo/config.toml    # default target (x86_64-unknown-uefi)
src/main.rs           # UEFI entry point, boot sequence, display backend selection, memory map, first-boot wizard, kprint/panic
src/display.rs        # resolution presets/parser, VBE/SVGA/GOP backend selection and runtime switching API
src/svga.rs           # VMware SVGA II PCI register/FIFO driver, SVGA_CMD_UPDATE presentation
src/gop.rs            # UEFI GOP runtime SetMode (keeps Boot Services, swaps firmware tables/segments)
src/fb.rs             # framebuffer text console (char grid, RGBX/BGRX, scrollback/selection) + GUI drawing/scaled blit + cursor, scale override, clipboard
src/gui.rs            # desktop (status bar/shared window/Apps taskbar), first-boot account wizard, app switching, click/drag/hover/resize/fullscreen event loop
src/apps.rs           # built-in apps: Paint, Clock, System Monitor, Snake + shared drawing helpers
src/settings_app.rs   # Settings control center (Appearance/Display/Aliases/About), wallpapers, resolution, scale, alias editing
src/files_app.rs      # built-in Files app: RSFS folder browsing/rename/copy/move/delete
src/canvas.rs         # offscreen canvas drawing primitives (line/circle/text/blit)
src/interrupts.rs     # GDT/TSS/IDT, PIC/PIT/PS2 keyboard+mouse, exception/IRQ handlers, IRQ rearm after firmware calls
src/keyboard.rs       # scancode set 1 -> ASCII, ring buffer
src/mouse.rs          # PS/2 mouse 3-byte packet decoder -> cursor movement
src/vmmouse.rs        # QEMU vmmouse absolute coordinate pointer driver (sysv64 ABI)
src/rtc.rs            # CMOS RTC read/set (UIP check + consecutive snapshot validation, BCD/12/24h)
src/vbe.rs            # Bochs VBE DISPI arbitrary resolution runtime switching (VRAM/alignment checks, restore on failure)
src/cpu.rs            # CPUID probe (vendor/brand/features/hypervisor)
src/block.rs          # 512-byte block layer: UEFI Block I/O + ATA PIO + native NVMe backends, 4Kn RMW adapter, diagnostics
src/nvme.rs           # native PCIe NVMe fallback (polling admin/I/O queues, identify, read/write/flush)
src/ata.rs            # legacy primary-master ATA PIO backend (LBA28 multi-sector PIO, cache flush)
src/rsfs.rs           # RSFS filesystem (GPT discovery/read-only probe/format/mount, FAT/directory cache, paths/folders, permissions/owner/group metadata, batch I/O, read/write/delete/df/fsck)
src/config.rs         # per-user /config/<user> settings (res/scale/wallpaper/aliases/history/clipboard, 0700/0600, reload after su)
src/users.rs          # accounts, first-boot setup, salted password hashes, current UID/GID, useradd/passwd/su helpers
src/serial.rs         # COM1 16550 (inline asm in/out), polled input
src/shell.rs          # line editor (Shell::feed) + command execution (history/Tab, pipes/redirection, grouped help, GUI button submit, scale/RSFS/account commands)
src/coreutils/mod.rs  # GNU coreutils-compatible built-in dispatch (date/echo/printf/seq/expr, id/groups/whoami, passwd/su/sudo/useradd, ...)
src/coreutils/fs.rs   # filesystem/disk commands (ls/cp/mv/rm/mkdir/stat/df/du/touch/truncate/...)
src/coreutils/text.rs # text commands (cat/head/tail/wc/sort/uniq/cut/paste/grep/tr/od/...)
src/coreutils/hash.rs # hash/encoding commands (md5sum/sha1sum/sha256sum/cksum/base32/base64)
src/coreutils/hashes.rs # extended hashes/encodings (sha224/384/512sum, b2sum, sum, basenc)
src/coreutils/extra.rs # arch, chmod/chown/chgrp/chcon, install, kill, link/ln, mkfifo/mknod, nice, numfmt, ...
src/coreutils/more.rs  # csplit, fmt, pr, ptx, tsort
src/allocator.rs      # 2 MiB static heap
scripts/mkimg.py      # GPT + FAT32 ESP + explicit blank RSFS partition image generator (no external tools needed)
scripts/test_storage.py # QEMU/OVMF storage test matrix (ATA/UEFI NVMe/AHCI/USB, native NVMe, 512B/4Kn, errors, Boot Services)
scripts/mkvmware.sh   # generate VMware VMDK + VMX + boot ISO bundle
scripts/mkefiiso.py   # FAT16 El Torito EFI boot ISO generator (patches platform ID)
build.sh / run.sh / run-gui.sh
```

## Lizenz

RustOS ist freie Software: Sie können es unter den Bedingungen der GNU General Public License, wie von der Free Software Foundation veröffentlicht, entweder Version 3 der Lizenz oder (nach Ihrer Wahl) jeder späteren Version, weiterverbreiten und/oder verändern.

Den vollständigen Text von GPL-3.0-or-later finden Sie in [LICENSE](LICENSE). Die GNU-coreutils-kompatiblen Befehle sind Rust-Implementierungen auf Basis des Verhaltens und der Algorithmen von GNU coreutils (Copyright © Free Software Foundation, Inc.) und werden unter derselben Lizenz vertrieben.
