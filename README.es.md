# RustOS v0.3 — un sistema operativo x86_64 bare-metal en Rust (UEFI)

[English](README.md) | [한국어](README.ko.md) | [日本語](README.ja.md) | [简体中文](README.zh-CN.md) | [Español](README.es.md) | [Français](README.fr.md) | [Deutsch](README.de.md)

> **Vibe coding**: RustOS es un proyecto de vibe coding — desarrollado mediante programación conversacional asistida por IA, donde la intención y los requisitos se describen en lenguaje natural y un agente de IA escribe, prueba e itera la implementación.

RustOS se construye como una **aplicación UEFI (`EFI/BOOT/BOOTX64.EFI`)**. El firmware
UEFI de OVMF/PC la ejecuta y entrega un framebuffer lineal de 32bpp; a partir de ahí el
kernel controla directamente la CPU, la pantalla, los temporizadores, el teclado, el ratón
y el disco. Se seleccionan automáticamente tres backends de pantalla:

- **Bochs VBE DISPI** (QEMU `-vga std`, Bochs, VirtualBox): programa modos `WxH`
  arbitrarios en tiempo de ejecución y finaliza los servicios de arranque con
  `ExitBootServices()`.
- **VMware SVGA II** (VMware Workstation/ESXi, 15ad:0405): programa modos `WxH`
  arbitrarios mediante los registros de E/S BAR0 de PCI y envía las regiones modificadas
  del framebuffer al host usando `SVGA_CMD_UPDATE` en la FIFO de comandos BAR2. Se llama a
  `ExitBootServices()`, por lo que no está limitado por la lista fija de modos del UEFI GOP
  de VMware.
- **UEFI GOP** (hardware UEFI real fuera de máquinas virtuales): mantiene vivos los
  servicios de arranque y llama a `GOP->SetMode()` del firmware en tiempo de ejecución para
  cambiar entre los modos que ofrece el firmware.

```
UEFI (OVMF / firmware real) -> EFI/BOOT/BOOTX64.EFI (`#[entry] fn main` in src/main.rs)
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
   ├─ sondea el almacenamiento en solo lectura, busca una partición RSFS en la GPT y la monta (sin autoformateo)
   ├─ first-boot account wizard when /etc/passwd is absent (root password + first user)
   ├─ activate the first user (UID 1000, /home/<name>), or root if no user exists
   └─ GUI event loop + PS/2 keyboard / serial (COM1) shell
```

## Características

- **Arranque UEFI**: se construye como una única imagen `BOOTX64.EFI` usando el target
  `x86_64-unknown-uefi` y el crate `uefi`. No se necesita un cargador de arranque en
  ensamblador ni un script de enlazador independientes.
- **Escritorio GUI**: un escritorio personalizado dibujado directamente sobre un
  framebuffer de 1280x800 por defecto (la disposición de ventanas, barra de tareas y aplicaciones se
  recalcula al cambiar la resolución en tiempo de ejecución, y los lienzos de las
  aplicaciones se escalan automáticamente en pantallas pequeñas). Usa un tema oscuro moderno
  «midnight glass» con esquinas redondeadas, sombras suaves y colores de acento por
  aplicación; las aplicaciones integradas y el asistente de cuentas del primer arranque
  comparten la misma paleta de tarjetas, botones, campos de entrada y listas redondeados.
  - Barra de estado superior: mosaico redondeado de logotipo/versión de RustOS, píldora de
    modo de ratón (`vmmouse abs` / `PS/2 mouse`) con punto de estado y píldora de reloj UTC
    en vivo del CMOS RTC (actualizado cada segundo).
  - Cromo de ventana compartido: ventana «midnight glass» con esquinas redondeadas y sombra
    suave, icono de título del color de cada aplicación y botones redondeados de barra de
    título con resaltado al pasar el ratón, con una sola aplicación activa a la vez. Arrastrar
    la barra de título mueve la ventana conservando el estado de la aplicación y el texto de
    desplazamiento; `X` la cierra y el lanzador `Apps` de la barra de tareas la reabre.
    Volver a pulsar el botón de la aplicación activa en la barra de tareas oculta la ventana
    y muestra una discreta tarjeta de ayuda que señala el botón `Apps`. Los botones de la
    barra de título la minimizan o maximizan/restauran; arrastre la
    esquina inferior derecha para cambiar su tamaño. Hacer doble clic en la barra de título, o
    arrastrarla hacia arriba hasta que el puntero llegue al borde superior de la pantalla,
    alterna la pantalla completa: se ocultan la barra superior y la barra de tareas, la ventana ocupa
    toda la pantalla y la barra de título permanece visible para hacer doble clic o usar el
    botón maximizar/restaurar y salir; al salir se restauran la geometría normal o maximizada
    anterior.
  - Aplicaciones integradas (se abren o cambian desde el lanzador `Apps` de la barra de tareas):
    - `Terminal`: viewport de consola de texto (72x32 caracteres por defecto) y shell. Use la rueda del ratón o Page Up/Down para recorrer hasta 512 líneas del historial.
      Arrastre sobre el texto para seleccionarlo; `Ctrl+Shift+C` lo copia al portapapeles interno de RustOS y `Ctrl+Shift+V` lo pega en el shell.
    - `Files`: gestor gráfico de archivos RSFS. Muestra la ruta de la carpeta actual, una
      lista con carpetas primero (tamaño/fecha) y botones `Up`/`Root`/`New Folder`/`Rename`/
      `Copy`/`Cut`/`Paste`/`Delete`/`Refresh` además de paginación. Clic para seleccionar,
      doble clic (o Enter) para entrar en carpetas, navegación con flechas, Backspace para
      subir y atajos `Ctrl+C`/`Ctrl+X`/`Ctrl+V`/`Ctrl+R`. Cada cambio se escribe
      inmediatamente en RSFS y se comparte con el shell (las carpetas se mueven con
      `Cut`/`Paste`; solo se pueden borrar carpetas vacías). Arrastre un archivo o carpeta
      sobre otra carpeta para moverlo; los archivos admiten copiar/pegar.
    - `Paint`: dibuja arrastrando el ratón sobre un lienzo de 760x420. Paleta de 12 colores,
      pinceles S/M/L, `Clear canvas` y `Save BMP...` (el diálogo de guardado muestra la
      carpeta actual y permite entrar/subir de carpeta, ir a la raíz, paginar, crear una
      carpeta, seleccionar un archivo y escribir un nombre; la imagen se codifica como BMP
      de 24 bits y se guarda en RSFS, se añade `.BMP` si no hay extensión y se muestra
      `Saving...` durante el guardado). En el diálogo, las flechas seleccionan
      elementos/navegan por carpetas, Enter abre/guarda, `Ctrl+U` limpia la entrada, Esc
      cierra y se recuerda la última carpeta de guardado. El dibujo se conserva al cambiar
      de aplicación.
    - `Clock`: reloj analógico (agujas de hora/minuto/segundo, marcas), hora UTC digital
      grande, fecha/día de la semana y barra de progreso de segundos. Lee el RTC y se
      actualiza cada segundo.
    - `Monitor`: resumen de uptime/ticks/IRQ/paquetes/modo de puntero/heap/RAM/vídeo/CPU y
      gráficas de barras de la actividad reciente de IRQ de ratón y teclado.
    - `Snake`: juego de serpiente en rejilla de 24x16. Flechas/WASD para moverse, `P` para
      pausar y Espacio/Enter o el botón `Restart` tras game over. Muestra puntuación,
      récord y longitud.
    - `Settings`: centro de control con cuatro pestañas laterales. `Appearance` muestra
      preajustes de fondo en vivo (`Midnight`, `Aurora`, `Sunset`, `Graphite`); `Display`
      cambia resolución (con botón `Auto` para el modo preferido del monitor/controlador)
      y escala de interfaz (`Auto`, `100%`, `125%`, `150%`, `200%`), y muestra GPU,
      modo preferido y monitor EDID detectados;
      `Aliases` lista, añade, elimina y borra alias del shell (Enter añade desde el campo);
      `About` muestra detalles de cuenta/sesión y ofrece `Open Terminal`, `Reset wallpaper`,
      `Reset scale`, `Reboot` y `Shutdown`. Los cambios se guardan en `/config/<user>` y se
      aplican de inmediato.
  - Barra de tareas inferior: barra flotante de esquinas redondeadas con solo dos botones
    dinámicos: el botón lanzador `Apps` y, mientras haya una ventana visible, el botón de la
    aplicación activa (con su punto de color, resaltado al pasar el ratón/pulsar y estado
    activo iluminado). `Apps` abre el panel «Applications» con una cuadrícula de las siete
    aplicaciones (`Terminal`, `Files`, `Paint`, `Clock`, `Monitor`, `Snake`, `Settings`) y una
    fila `SYSTEM` con `Help`, `Clear`, `Reboot` y `Shutdown`; pulsar `Esc` o hacer clic fuera
    lo cierra. Los comandos del sistema cambian al terminal y ejecutan el comando del shell,
    reabriendo la ventana aunque esté cerrada. La barra de tareas queda fijada abajo y mantiene
    al menos el 100 % de escala con etiquetas de 16 px sea cual sea la escala de la interfaz,
    por lo que sigue siendo legible y pulsable incluso con `scale 50`.
  - Los marcos de las aplicaciones se renderizan en un búfer fuera de pantalla de 1080x500 y
    se vuelcan de una vez; al arrastrar se copian los píxeles existentes, así que las
    actualizaciones no parpadean. En VMware SVGA solo se envía el cuadro delimitador de los
    píxeles cambiados mediante `SVGA_CMD_UPDATE`, manteniendo la entrada receptiva incluso a
    4K/5K.
- **Sistema de archivos RSFS**: el sistema de archivos propio del SO.
  - La imagen de disco de desarrollo incluye una partición `RustOS RSFS` (32 MiB) en su
    GPT; el kernel escanea las entradas GPT de cada dispositivo de bloques utilizable para
    encontrarla. Está completamente separada del ESP FAT32.
  - Diseño en disco: superbloque (magia/versión/diseño `RSFS`) + tabla de cadena de bloques
    (papel FAT) + tabla compartida de entradas de directorio (512 entradas de 64 bytes) +
    bloques de datos. Cada entrada almacena nombre/tamaño/mtime/primer bloque de datos (la
    cadena de bloques vive en la tabla FAT), indicadores (`flags` en el byte 40: bit 0 usado,
    bit 1 carpeta), ID de carpeta padre (`parent` en el byte 52, 0 para la raíz), modo (`mode`
    en el byte 49) e IDs de propietario/grupo (`uid` en el byte 56, `gid` en el byte 60) en
    bytes que estaban reservados en el formato original. Las entradas planas de particiones
    v1 existentes siguen siendo compatibles de forma natural como archivos normales con
    `parent=0` y modos predeterminados (carpetas `0755`, archivos `0644`), y la versión sigue
    siendo 1. Se admiten archivos vacíos, archivos grandes de varios bloques y carpetas
    anidadas.
  - Cada entrada lleva bits de permisos estilo Unix e IDs de propietario/grupo (`chmod`,
    `chown`, `chgrp`). Los archivos nuevos usan `0644` y las carpetas `0755` por defecto, con
    el usuario creador como propietario; el directorio raíz es `0755` `root:root` (0:0). Las
    comprobaciones de lectura/escritura y de búsqueda/listado/creación de directorios usan
    los bits de propietario/grupo/otros, y root las omite. Solo el propietario o root puede
    `chmod`, y solo root puede cambiar la propiedad. `ls -l` y `stat` muestran los permisos e
    IDs guardados. `format`/`mkfs` requieren root.
  - Capa de almacenamiento: `src/block.rs` expone sectores lógicos de 512 bytes a RSFS
    con tres backends: UEFI Block I/O (NVMe, SATA/AHCI y almacenamiento USB expuestos por
    el firmware), ATA PIO legacy del maestro primario (LBA28 multisector
    `REP INSW/OUTSW`, para QEMU/IDE y rutas que salen de Boot Services) y un respaldo
    nativo PCIe NVMe por sondeo (`src/nvme.rs`) para controladoras que el firmware no
    expone como Block I/O utilizable. Los dispositivos de bloque lógico de 512 bytes, 2Kn
    y 4Kn se admiten mediante un adaptador de 512 bytes; los medios 4Kn usan
    lectura-modificación-escritura para actualizaciones parciales sin cambiar el diseño
    RSFS v1. Se detectan y notifican medios de solo lectura, cambios de medio extraíble,
    vaciado de caché de escritura y errores de E/S. UEFI Block I/O mantiene Boot Services
    activo y nunca se llama tras `ExitBootServices()`; el ATA nativo y el respaldo nativo
    NVMe siguen disponibles en las rutas que los finalizan. El driver NVMe nativo cubre un
    espacio de nombres activo y una cola de E/S por sondeo por controladora, un tamaño de
    página de controladora de 4 KiB, una ventana DMA de 8 KiB, y no admite MSI/MSI-X,
    mapeo IOMMU ni recuperación por extracción en caliente/reinicio; las controladoras
    añadidas en caliente se detectan con `storage rescan` si el puente superior tiene una
    ventana de memoria libre. Las controladoras ya utilizables mediante Block I/O del
    firmware se dejan al firmware. No hay drivers nativos
    de controladora AHCI/SCSI/USB, así que esos dispositivos siguen dependiendo de UEFI
    Block I/O del firmware. Como ayuda de prueba, compile con
    `./build.sh --features force-native-nvme` para ejercitar el respaldo nativo. La entrada
    USB admite teclados y ratones HID boot expuestos por el firmware mediante sondeo
    síncrono de `EFI_USB_IO_PROTOCOL` mientras Boot Services siguen activos. Esta ruta es
    experimental y depende de la implementación del controlador USB y del protocolo HID
    del firmware.
  - Cachea en memoria la tabla de entradas de directorio (32 KiB) y la FAT, por lo que las
    consultas de `ls`/`stat`/`cat` no tocan el disco; la lectura/escritura/copia de archivos
    transfiere bloques contiguos en lotes multisector. El formateo/montaje/volcado de FAT
    también agrupa sectores contiguos, y `df` sigue los bloques usados de forma incremental.
    Guardar/copiar un `DRAW.BMP` de 1 MiB tarda solo decenas de milisegundos.
  - Al arrancar, RustOS sondea el almacenamiento en solo lectura, escanea la GPT de cada
    dispositivo y monta primero el volumen RSFS válido del disco de arranque (o, si no,
    otro volumen RSFS válido). El generador de la imagen QEMU (`scripts/mkimg.py`) prepara
    explícitamente su partición RSFS vacía; un volumen físico vacío o desconocido queda
    intacto y requiere `format`/`mkfs` explícito de root antes de usarlo. Recrear la imagen
    con `./build.sh` conserva la partición RSFS existente.
  - Las rutas usan `/`, admiten absolutas (`/a/b`) y relativas (`a/b`), `.`/`..`, y `/`
    inicial/duplicada, hasta 127 bytes. Cada nombre tiene como máximo 32 bytes; se rechazan
    espacios en blanco, `/`, `\`, caracteres de control y nombres `.`/`..`.
  - Desde el shell se gestionan archivos/carpetas con `ls`, `cd`, `pwd`, `mkdir`, `rmdir`,
    `cat`, `save`, `append`, `rm`, `touch`, `cp`, `mv`, `stat`, `df`, `fsck` y `format`
    (`mkfs`), o se usa la aplicación GUI `Files` para navegar, crear carpetas, renombrar,
    copiar/mover y borrar, o el diálogo `Save BMP...` de Paint para elegir/crear una carpeta
    y guardar con un nombre. Si el destino de `cp`/`mv` es una carpeta existente, se conserva
    el nombre original dentro de ella; solo se pueden `rmdir`-ear carpetas vacías (la raíz,
    la carpeta actual y sus ancestros están protegidos, y `mv` rechaza mover una carpeta
    dentro de sí misma o de un descendiente). Al sobrescribir un archivo existente con
    `save` se pregunta primero `Overwrite? [y/N]`.
- **Cambio de resolución**: se cambia en tiempo de ejecución con `res WxH` del shell (alias
  `resolution`) conservando el estado de las aplicaciones, redibujando la disposición de
  ventanas/barra de tareas/terminal y escalando el lienzo de Paint y las vistas de las aplicaciones.
  - **Resolución automática al arrancar**: al iniciar, RustOS identifica de solo
    lectura el controlador PCI de pantalla, puntúa todos los handles UEFI GOP
    (priorizando timing EDID compatible, metadatos EDID, consola principal, modo
    32bpp utilizable y mayor área), lee la resolución nativa, fabricante, código
    de producto y nombre desde `EdidActive`/`EdidDiscovered`, recurre al modo
    GOP activo del firmware si no hay EDID utilizable y usa `1280x800` solo si
    ninguno encaja (en Bochs VBE redondeando el ancho a múltiplo de 8). Las
    anulaciones manuales guardadas en `/config/<user>/res` se siguen aplicando.
  - `res` (sin argumentos): muestra la resolución actual, el backend, el estado
    automático/manual, el modo preferido, GPU PCI/cantidad de handles GOP, datos
    EDID del monitor y los modos disponibles.
  - `res auto` (`res reset`): borra el modo manual guardado y vuelve al modo
    preferido del monitor/controlador.
  - **34 presets**: 640x480, 720x480, 720x576, 800x600, 832x624, 960x540, 960x640,
    1024x600, 1024x768, 1152x864, 1280x720, 1280x768, 1280x800, 1280x960, 1280x1024,
    1360x768, 1366x768, 1400x1050, 1440x900, 1600x900, 1600x1200, 1680x1050, 1920x1080,
    1920x1200, 1920x1440, 2048x1152, 2048x1536, 2560x1080, 2560x1440, 2560x1600,
    3440x1440, 3840x2160, 4096x2160, 5120x2880.
  - **Resoluciones personalizadas**: cualquier `WxH` en el rango 640x480..8192x8192, p. ej.
    `res 1232x776`.
  - **Ruta Bochs VBE**: `W` debe ser múltiplo de 8 y el framebuffer de 32bpp debe caber en
    la memoria de vídeo (64 MiB en los scripts de ejecución); modos como 1366x768, cuya
    anchura no es múltiplo de 8, producen un error claro porque QEMU VBE trunca la anchura a
    múltiplos de 8 (usa `1360x768` o el `1366x768` de GOP en su lugar). 64 MiB admite hasta
    5120x2880.
  - **Ruta VMware SVGA**: programa directamente los registros de E/S heredados BAR0 de PCI
    15ad:0405 (SVGA II) `SVGA_REG_ENABLE`, `SVGA_REG_WIDTH/HEIGHT` y `PITCHLOCK`. Tras
    inicializar la FIFO BAR2, cualquier modo lineal de 32bpp que quepa en 64 MiB de VRAM y
    respete los límites `svga.maxWidth`/`maxHeight` se puede cambiar de inmediato, incluidos
    los 34 presets y `WxH` arbitrarios como 1366x768 o 5120x2880. Como el host de VMware no
    escanea la VRAM continuamente, tras dibujar el framebuffer los comandos
    `SVGA_CMD_UPDATE` de las regiones modificadas se encolan y envían con `SVGA_REG_SYNC`.
    Las variantes SVGA3 cuya FIFO se basa en GMR no se fuerzan; vuelven a UEFI GOP.
  - **Ruta UEFI GOP (hardware real)**: solo se pueden seleccionar modos lineales
    32bpp RGBX/BGRX anunciados por el firmware; `res` lista los modos realmente disponibles.
    Como los Boot Services siguen vivos, `SetMode` en tiempo de ejecución funciona aunque
    sería imposible tras `ExitBootServices`. Alrededor de las llamadas en tiempo de ejecución
    se restauran el GDTR/IDTR originales del firmware y los selectores de segmento, y
    después se vuelven a poner el GDT/IDT/segmentos del kernel. Como el `SetMode` del
    firmware puede alterar PIC/PIT/APIC, los temporizadores/IRQ se reconfiguran tras la
    llamada.
  - En resoluciones pequeñas (640x480, 800x600, etc.) los glifos se reducen, y en
    resoluciones mayores que 1280x800 la ventana, la barra superior, la barra de tareas, la
    fuente de mapa de bits, el cursor y el lienzo fijo de 1080x500 se amplían proporcionalmente
    según `min(w / 1280, h / 800)` con un mínimo del 100% (con mapeo inverso de coordenadas
    del ratón y escala entera de fuente/cursor limitada para que la barra de tareas siempre
    quepa), de modo que Files/Paint/Clock/Monitor/Snake siguen siendo usables de 640x480 a
    4K/5K. La propia barra de tareas nunca baja del 100% y usa etiquetas de al menos 16 px,
    así que reducir la escala de la interfaz (incluido `scale 50`) no puede sacarla de la
    pantalla ni volverla difícil de pulsar; el panel Applications también se reduce para caber
    en pantallas pequeñas.
  - **Comando de escala de interfaz**: `scale` muestra la escala efectiva (automática o
    manual), la resolución y los multiplicadores de fuente/cursor; `scale 150`, `scale 1.5`
    o `scale 200%` fija una escala manual en el rango 50–400% (0.5–4.0), y `scale auto`
    (`scale reset`) vuelve a la escala automática. El ajuste se guarda por usuario en
    `/config/<user>/scale` y se recarga al arrancar y tras `su`.
  - Para verificar la ruta GOP sin hardware real, compila con
    `./build.sh --features force-gop`; incluso en QEMU se omite VBE y se usa el cambio de
    modo en tiempo de ejecución de UEFI GOP.
- **Ajuste del reloj**: ajusta el CMOS RTC directamente con
  `date set YYYY-MM-DD HH:MM:SS` o `settime` (`HH:MM:SS` solo conserva la fecha); consulta
  el UTC actual con `date`/`time`. El reloj mostrado por el SO (barra de estado/aplicación
  Clock/`date`/marcas de tiempo RSFS) está desplazado respecto al RTC de hardware por
  `CLOCK_OFFSET_SECS` en `src/rtc.rs`, actualmente `-60` segundos (un minuto atrasado).
  `date set` escribe el RTC para que la hora introducida aparezca bajo el reloj mostrado
  (desplazado).
- **Consola personalizada**: dibuja una fuente de mapa de bits (8x8, escala 2x)
  directamente en el framebuffer lineal 32bpp de UEFI GOP (maneja RGBX/BGRX
  automáticamente). Mantiene una rejilla de caracteres para redibujar el texto limpiamente
  tras mover/ocultar la ventana. Admite desplazamiento, retroceso y ajuste de línea.
- **Ratón**: decodificador de paquetes de 3 bytes del ratón PS/2 (IRQ12) + modo de
  coordenadas absolutas `vmmouse` de QEMU + cursor de flecha por software dibujado
  directamente en el framebuffer (guardado/restauración de píxeles). Vuelve
  automáticamente al movimiento relativo PS/2 si `vmmouse` no está presente; ambas rutas
  controlan los clics/arrastres de la GUI mediante el mismo estado `mouse::BUTTONS`.
- **Optimizaciones de rendimiento**: las compilaciones release usan `opt-level=3` + fat LTO
  + `codegen-units=1`. Los glifos del framebuffer copian búferes de línea de escaneo fila a
  fila (`rep movsd`/`rep stosd`), el texto del lienzo de las aplicaciones se escribe por
  tramos y el blit escalado usa pasos de punto fijo para eliminar la división entera. El
  bucle de eventos redibuja el cursor solo cuando hay movimiento de ratón pendiente, por lo
  que el estado inactivo no provoca actualizaciones de pantalla del host.
- **Interrupciones propias**: GDT/TSS (IST de doble fallo), IDT, todos los manejadores de
  excepciones x86 y manejo de IRQ espurias.
- **Temporizador**: PIT de 100 Hz incrementa `ticks`; `uptime` muestra el tiempo desde el
  arranque.
- **Teclado**: inicialización PS/2 i8042 (IRQ1 + traducción set2→set1 + escaneo
  habilitado), distribución US, Shift/Caps Lock, Backspace, Ctrl+C (Ctrl izquierdo/derecho)
  y Enter/Slash del teclado numérico.
- **Edición del shell**: historial de comandos ↑/↓ (16 entradas, incluido `ESC[A/B` por
  serie), autocompletado de comandos con Tab.
- **Alias del shell**: defina alias persistentes con `alias nombre=comando` (o
  `alias nombre comando`), lístelos/muéstrelos con `alias [NAME]` y elimínelos con
  `unalias NAME...` o `unalias -a`. Los alias se expanden en posiciones de comando (inicio de
  línea y tras `;` o `|`), siguen alias encadenados con protección de bucles, conservan
  argumentos finales y se completan con Tab. Se guardan por usuario en
  `/config/<user>/aliases` y se cargan al arrancar y tras `su`.
- **Dos rutas de entrada**: teclado PS/2 y serie COM1.
- **Sondeo de hardware**: `cpu` (CPUID), `disk`/`storage [list|rescan|select N]`
  (dispositivos de bloque, backend/bus, tamaño de sector, capacidad, rol de arranque/datos,
  motivos de omisión y selección RSFS), `date` (CMOS RTC UTC), `memmap` (mapa de memoria
  UEFI detallado). El RTC comprueba la bandera
  de actualización en curso (UIP) antes/después de leer y solo acepta dos instantáneas
  consecutivas coincidentes, evitando lecturas erróneas puntuales en los límites de
  minuto/segundo.
- **Asignador de heap**: heap BSS estático de 2 MiB (`linked_list_allocator`).
- **Pantalla de pánico**: imprime el mensaje de pánico en pantalla y por serie, y luego
  se detiene.
- **Control de energía**: `reboot` (ACPI 0xCF9 + reinicio 8042, respaldo por triple fallo),
  `shutdown` / `shutdown -now` (ACPI S5).

## Requisitos

- Rust **nightly** (usa `abi_x86_interrupt`) + target `x86_64-unknown-uefi` (seleccionado
  automáticamente por `rust-toolchain.toml`)
- `qemu-system-x86_64` y `edk2-ovmf` (firmware UEFI OVMF), `python3`
  - Arch: `sudo pacman -S qemu-system-x86 edk2-ovmf python`

## Compilación

```sh
./build.sh            # compilación dev (optimización por defecto opt-level = 2)
./build.sh --release  # compilación release
# -> target/esp/EFI/BOOT/BOOTX64.EFI
# -> target/rustos-efi.img  (GPT + FAT32 ESP + RSFS partition, 67 MiB)
```

Pruebas de almacenamiento (matriz QEMU/OVMF): `python3 scripts/test_storage.py [TEST ...]`
— `python3 scripts/test_storage.py --list` lista los casos. Los casos
`native_nvme_512`, `native_nvme_4kn` y `native_nvme_hotplug` compilan un EFI
debug aparte con `--features force-native-nvme` (o usan
`RUSTOS_NATIVE_NVME_EFI`) y verifican el respaldo nativo tras
`ExitBootServices()`, incluida la detección de conexión en caliente mediante
`storage rescan`.

### Paquete VMware / ISO de arranque UEFI

```sh
./build.sh --release
./scripts/mkvmware.sh
# -> target/vmware/RustOS/RustOS.vmx   (VMware Workstation UEFI VM)
# -> target/vmware/RustOS/RustOS.vmdk  (IDE monolithicSparse disk)
# -> target/rustos.iso                (UEFI El Torito boot ISO)
# -> target/vmware/RustOS/RustOS.iso   (ISO copy)
```

- `scripts/mkvmware.sh` convierte `target/rustos-efi.img` en un VMDK
  `adapter_type=ide` con `qemu-img` y escribe el VMX. El paquete conecta el VMDK a
  `ide0:0` porque esa ruta funciona con el backend ATA PIO heredado sin depender de
  UEFI Block I/O ni de mantener activos los Boot Services. El firmware de VMware también
  puede exponer discos SATA, NVMe o SCSI mediante UEFI Block I/O según el controlador
  virtual y la versión del firmware, pero esa ruta depende del firmware y no está
  verificada en este paquete; si no se detecta un disco, revise `disk`/`storage` y
  conéctelo a `ide0:0`. Existe un respaldo nativo NVMe para controladoras no expuestas
  por el firmware, pero el NVMe de VMware no está verificado y los controladores nativos
  AHCI/SCSI no están implementados.
- `scripts/mkefiiso.py` construye una imagen de arranque El Torito FAT16 de 4 MiB con
  `EFI/BOOT/BOOTX64.EFI` y crea la ISO con el `mkisofs` incluido en VMware (o el
  `mkisofs`/`genisoimage`/`xorriso` del sistema), luego parchea el ID de plataforma El
  Torito a EFI (`0xEF`). La ISO no tiene partición RSFS, así que al arrancar imprime
  `[warn] RSFS: RSFS is not mounted` y los comandos de archivo no están disponibles, pero
  el shell y el escritorio GUI funcionan normalmente.
- **Uso con VMware Workstation**: abre `target/vmware/RustOS/RustOS.vmx` y enciende
  (`vmrun start target/vmware/RustOS/RustOS.vmx gui`). El firmware es UEFI, memoria
  512 MiB, disco VMDK IDE, VRAM 64 MiB, `svga.maxWidth=5120` / `svga.maxHeight=2880`; el
  registro serie va a `serial.log` en la carpeta de la VM. Arrancar con el backend nativo
  VMware SVGA II admite los 34 presets y `res WxH` personalizados incluso después de
  `ExitBootServices` (incluidos 1366x768, 3840x2160 y 5120x2880). En un entorno de prueba
  (Workstation 26) se verificaron VNC/pantalla del host, refresco de fotograma completo
  tras cambiar de modo, clic/arrastre de vmmouse, creación/navegación/entrada de nombre en
  el diálogo de guardado de Paint y la disposición escalada de 640x480.
- **Arranque solo desde ISO**: al crear una VM nueva en VMware, configura el firmware como
  UEFI y conecta `target/rustos.iso` (o el `RustOS.iso` del paquete) a CD/DVD. Sin disco
  separado, RSFS avisa y el shell/GUI arrancan sin almacenamiento persistente; usa el
  VMDK/VMX para archivos persistentes.
- **Headless/VNC**: VNC está deshabilitado en el VMX por defecto. Para ver la pantalla por
  VNC, añade `RemoteDisplay.vnc.enabled = "TRUE"` y `RemoteDisplay.vnc.port = "5901"` al
  VMX.

## Ejecución

```sh
./run.sh       # headless: serial console attached to the terminal
./run-gui.sh   # GUI window (1280x800 desktop, serial also attached to terminal)
```

`run.sh` / `run-gui.sh` localizan `OVMF_CODE` / `OVMF_VARS` del sistema y arrancan
`target/rustos-efi.img` con `-machine pc` + `-vga std` + `-global VGA.vgamem_mb=64`
(64 MiB de memoria de vídeo admiten hasta 5120x2880). `run-gui.sh` abre una ventana GTK en
X11/XWayland (`GDK_BACKEND=x11`); vmmouse entrega el puntero del host en coordenadas
absolutas, así que no se requiere captura del puntero.
`-display gtk,show-menubar=off,zoom-to-fit=off` y `GDK_SCALE=1`/`GDK_DPI_SCALE=1`
desactivan la barra de menús y el escalado del host, de modo que una resolución que quepa en
el monitor del host (p. ej. 1920x1080) coincide 1:1 píxel a píxel con el tamaño de la
ventana GTK y el framebuffer del invitado. Las resoluciones mayores que el monitor del host
siguen cambiando correctamente en el invitado, pero parte de la ventana puede extenderse
fuera de pantalla. En modo GUI tanto el teclado PS/2 como la entrada serie entran en el
mismo shell.

## Comandos del shell

| Comando | Descripción |
|---|---|
| `help [TOPIC]` | Ayuda agrupada (`all`, `shell`, `files`, `text`, `system`, `users` o `COMMAND`; también temas `pipes`, `redirect`, `terminal`) |
| `clear` | Limpia la pantalla |
| `echo TXT` | Imprime TXT (soporta `-n`, `-e`, `-E`) |
| `info` | Información de sistema/CPU/framebuffer/ratón/interrupciones |
| `mem` | Resumen del mapa de memoria UEFI |
| `memmap` | Mapa de memoria UEFI detallado (base/páginas/tamaño/tipo) |
| `cpu` | CPUID: fabricante/marca/familia/modelo/características/hipervisor |
| `disk` | Muestra diagnóstico de dispositivos de bloque (backend/bus, modelo, capacidad, tamaño de bloque, rol, estado de omisión/RSFS) |
| `storage [list\|rescan\|select N]` | Muestra el informe de almacenamiento, reexplora tras cambiar medios extraíbles o selecciona el dispositivo N |
| `date` | Hora actual del CMOS RTC (UTC) |
| `date set YYYY-MM-DD HH:MM:SS` | Ajusta la hora del CMOS RTC (`HH:MM:SS` solo permitido) |
| `settime YYYY-MM-DD HH:MM:SS` | Ajusta el reloj (igual que `date set`) |
| `time` | Alias de `date` |
| `res` | Muestra la resolución actual, estado auto/manual, modo preferido y modos soportados |
| `res auto` | Sigue el modo preferido del monitor/controlador (limpia `/config/<user>/res`; alias `res reset`) |
| `res WxH` | Cambia la resolución en tiempo de ejecución (34 presets o personalizada 640x480..8192x8192) |
| `resolution WxH` | Alias de `res` |
| `scale [PCT\|auto\|reset]` | Muestra o fija la escala de interfaz (`auto`/`reset`, `50..400`, `0.5..4.0` o `150%`; se guarda en `/config/<user>/scale`) |
| `alias [NAME[=VALUE]]` | Lista alias, muestra `NAME` o define/reemplaza un alias persistente (también acepta `alias NAME VALUE`; se guarda en `/config/<user>/aliases`, hasta 64 alias) |
| `unalias NAME...` | Elimina uno o más alias (`-a` borra todos; se guarda en `/config/<user>/aliases`) |
| `ls [OPTION...] [PATH...]` | Lista carpetas RSFS (por defecto: carpeta actual; `-l` muestra permisos/propietario/grupo/tamaño/fecha, además de `-a`, `-h`, `-R`, `-F`, ...) |
| `cd PATH` | Cambia la carpeta actual (`.`/`..`/rutas absolutas/relativas) |
| `pwd` | Imprime la ruta absoluta de la carpeta actual |
| `mkdir [-p] PATH...` | Crea carpetas (`-p` crea también los padres que falten; permite varias rutas) |
| `rmdir PATH...` | Elimina carpetas vacías (`-p` elimina también los padres; rechaza la raíz, la carpeta actual y los ancestros) |
| `cat [PATH...]` | Imprime archivos RSFS (sin archivo, lee la entrada de tubería/redirección) |
| `save PATH TEXT...` | Crea un archivo de texto en RSFS (pregunta antes de sobrescribir) |
| `append PATH TEXT...` | Añade texto a un archivo RSFS |
| `rm PATH...` | Borra archivos RSFS (`-r` borra carpetas recursivamente protegiendo raíz/carpeta actual/ancestros; `-f` ignora archivos ausentes) |
| `touch PATH...` | Crea archivos vacíos si faltan; a los existentes les renueva la fecha (`-c` omite la creación) |
| `cp [OPTION...] SRC... DST` | Copia archivos RSFS (`-r`/`-R`/`-a` copian carpetas, `-p` conserva modo/propietario, `-n` no sobrescribe; DST carpeta = copia dentro; archivo = sobrescribe) |
| `mv [OPTION...] SRC... DST` | Renombra/mueve archivos o carpetas RSFS (`-n`, `-v`; DST carpeta = mueve dentro; una carpeta no puede moverse a sí misma ni a un descendiente) |
| `stat [OPTION...] PATH...` | Muestra metadatos de la entrada RSFS (tipo/tamaño/bloques/modo/propietario/grupo/mtime; `-c FORMAT` para salida personalizada) |
| `df` | Muestra el uso de RSFS (bloques de 1K por defecto; `-h`, `-m`; montado en `/`) |
| `fsck` | Comprobación de integridad de RSFS (cadenas/tamaños/fugas/enlaces cruzados/padres de carpeta) |
| `format` | Formatea RSFS (solo root; borra todos los archivos) |
| `mkfs` | Alias de `format` (solo root) |
| `ticks` | Ticks del temporizador desde el arranque |
| `uptime` | Tiempo desde el arranque |
| `sleep N...` | Espera según ticks del PIT (sufijos `s`/`m`/`h`/`d` y decimales, máximo 60 s, inactivo con `hlt`) |
| `history` | Muestra el historial de comandos (16 entradas; ↑/↓ las recuperan) |
| `sudo COMMAND...` | Autentica con la contraseña root y ejecuta un comando como root (caché de 15 minutos por UID; `sudo su root` mantiene una sesión root) |
| `su [USER]` | Cambia de cuenta (otra cuenta no root requiere su contraseña; `su root` directo se rechaza a usuarios no root; recarga `/config`) |
| `useradd [-m] [-u UID] [-g GID] NAME` | Añade una cuenta bloqueada (solo root; `-m` crea `/home/NAME`) |
| `passwd [USER]` | Cambia la contraseña propia (root puede cambiar cualquier cuenta; un no root debe introducir la actual) |
| `id [USER]` / `whoami` / `groups [USER]` | Muestra IDs de cuenta, nombre de usuario o grupo |
| `reboot` | Reinicia (reinicio ACPI/8042, respaldo por triple fallo) |
| `shutdown` / `shutdown -now` | Apaga mediante ACPI S5 |
| `halt` | Detiene la CPU |
| `crash` | Provoca un pánico del kernel (demo) |

El shell también ofrece comandos compatibles con GNU coreutils. Los comandos existentes
del shell que comparten nombre — `cat`, `cp`, `date`, `df`, `echo`, `ls`, `mkdir`, `mv`,
`pwd`, `rm`, `rmdir`, `sleep`, `stat`, `time`, `touch`, `uptime` — se ejecutan mediante las
implementaciones de coreutils.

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

Los comandos compatibles con GNU coreutils están integrados en el kernel Rust `no_std` bajo `src/coreutils/`. La compatibilidad depende del comando y de sus opciones; no están disponibles las funciones que el entorno bare metal aún no ofrece, como control de procesos, enlaces simbólicos, nodos de dispositivo y contextos SELinux.

En el primer arranque con RSFS vacío o cuando falta `/etc/passwd`, el asistente inicial pide una contraseña de root y su confirmación, un nombre de usuario y una contraseña de usuario con confirmación (Tab/Enter se mueven entre campos; las contraseñas se ocultan y requieren al menos 4 caracteres). El nombre de usuario tiene 1–24 caracteres ASCII de letras, dígitos, `_` o `-`, debe empezar por letra o dígito y no puede ser `root`. Las cuentas y los hashes con sal por cuenta (SHA-256 con 1024 iteraciones) se guardan en `/etc/passwd` (modo `0600`, propietario `root:root`). El primer usuario se crea con UID/GID 1000 y `/home/<nombre>` (`0700`), y el sistema inicia en la sesión y carpeta personal de ese usuario (o como root si no existe una cuenta UID 1000). `sudo COMANDO [ARGS...]` autentica con la contraseña de root y ejecuta un comando como root; la autenticación correcta se conserva 15 minutos para ese UID. `sudo su root` (o `sudo su`) abre una sesión root persistente, mientras que `su root` directo se rechaza a usuarios no root. `su [USER]` cambia de cuenta, requiere la contraseña de la cuenta destino al cambiar a otra cuenta no root y recarga la configuración `/config` de ese usuario; root puede cambiar sin contraseña. Añada cuentas con `sudo useradd [-m] [-u UID] [-g GID] NAME` (solo root; los UID/GID se asignan automáticamente desde 1000, el GID por defecto es el UID y `-m` crea `/home/NAME` con modo `0700`); las cuentas nuevas empiezan bloqueadas (`!`) hasta que `sudo passwd NAME` fije una contraseña. `passwd [USER]` cambia la contraseña de la cuenta actual o, para root, de cualquier cuenta; un usuario no root que cambie una contraseña existente debe introducir primero la actual, y las contraseñas requieren al menos 4 caracteres. `id [USER]`, `whoami`, `groups [USER]`, `who`, `users` y `logname` muestran la cuenta activa o consultan una cuenta local. La configuración por usuario se guarda en `/config/<usuario>` (`/config` es `0755` `root:root`, cada directorio de usuario es `0700` propiedad de ese usuario y los archivos son `0600`), incluyendo resolución (`res`), escala de interfaz (`scale`, `scale [auto|50..400|0.5..4.0]`), fondo de escritorio (`wallpaper`), alias del shell (`aliases`, un `name=command` por línea), historial de comandos (`history`) y portapapeles interno de la terminal (`clipboard`); se carga al arrancar y después de cambiar de cuenta con `su`, y la mayoría también se puede cambiar en la aplicación `Settings`. RSFS guarda bits de permisos estilo Unix e IDs de propietario/grupo por entrada (archivos nuevos `0644`, carpetas nuevas `0755`, propiedad del creador; directorio raíz `0755` `root:root`), aplica los bits de lectura/escritura de propietario/grupo/otros y las comprobaciones de búsqueda/listado/creación de directorios en las operaciones de archivo, y permite que root omita estas comprobaciones. El propietario (o root) puede cambiar el modo con `chmod`; solo root puede cambiar la propiedad con `chown`/`chgrp`; `format`/`mkfs` también requieren root. El contexto de cuenta vive en el kernel y no aísla procesos ni protege frente al código del kernel o al acceso físico al disco.

`grep` admite expresiones regulares básicas (`.`, `*`, `^`, `$`) y opciones comunes como
`-i`, `-v`, `-n`, `-c`, `-l`, `-F`, `-x` y `-w`. `tr` admite rangos de bytes,
traducción, eliminación y compresión; `tee` escribe la entrada de tubería en archivos
RSFS. `join` combina dos archivos por un campo clave, `split` escribe trozos en RSFS y
`dd` admite `if=`, `of=`, `bs=`, `count=` y `skip=`.

La salida de un comando se puede canalizar al siguiente: `cat notes.txt | sort | uniq` o
`echo hello world | wc`. Los comandos de texto sin operando de archivo leen la entrada de
la tubería. El shell también admite redirección de RSFS: `ls -l > out.txt`,
`echo more >> out.txt`, `wc -l < out.txt` (también usable con tuberías:
`cat a.txt | sort > sorted.txt`). Los caracteres `|`, `<` y `>` entre comillas se tratan
como caracteres normales.

## Estructura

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

## Licencia

RustOS es software libre: puede redistribuirlo y/o modificarlo bajo los términos de la GNU General Public License publicada por la Free Software Foundation, ya sea la versión 3 de la Licencia o (a su elección) cualquier versión posterior.

Consulte [LICENSE](LICENSE) para el texto completo de GPL-3.0-or-later. Los comandos compatibles con GNU coreutils son implementaciones en Rust basadas en el comportamiento y los algoritmos de GNU coreutils (Copyright © Free Software Foundation, Inc.) y se distribuyen bajo la misma licencia.
