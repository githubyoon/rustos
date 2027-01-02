# RustOS v0.3 — un OS x86_64 bare-metal écrit en Rust (UEFI)

[English](README.md) | [한국어](README.ko.md) | [日本語](README.ja.md) | [简体中文](README.zh-CN.md) | [Español](README.es.md) | [Français](README.fr.md) | [Deutsch](README.de.md)

> **Vibe coding** : RustOS est un projet de vibe coding — développé par programmation conversationnelle assistée par IA, où l'intention et les exigences sont décrites en langage naturel et un agent IA écrit, teste et itère l'implémentation.

RustOS est construit comme une **application UEFI (`EFI/BOOT/BOOTX64.EFI`)**. Le
micrologiciel UEFI d'OVMF/PC l'exécute et transmet un framebuffer linéaire 32bpp ; à partir
de là, le noyau contrôle directement le CPU, l'affichage, les timers, le clavier, la souris
et le disque. Trois backends d'affichage sont sélectionnés automatiquement :

- **Bochs VBE DISPI** (QEMU `-vga std`, Bochs, VirtualBox) : programme des modes `WxH`
  arbitraires à l'exécution et termine les services de démarrage avec
  `ExitBootServices()`.
- **VMware SVGA II** (VMware Workstation/ESXi, 15ad:0405) : programme des modes `WxH`
  arbitraires via les registres d'E/S PCI BAR0 et pousse les régions modifiées du
  framebuffer vers l'hôte avec `SVGA_CMD_UPDATE` sur la FIFO de commandes BAR2.
  `ExitBootServices()` est appelé, donc il n'est pas limité par la liste fixe de modes de
  l'UEFI GOP de VMware.
- **UEFI GOP** (matériel UEFI réel hors machines virtuelles) : conserve les services de
  démarrage actifs et appelle `GOP->SetMode()` du micrologiciel à l'exécution pour basculer
  entre les modes fournis par le micrologiciel.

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
   ├─ sonde le stockage en lecture seule, cherche une partition RSFS dans la GPT et la monte (sans formatage automatique)
   ├─ first-boot account wizard when /etc/passwd is absent (root password + first user)
   ├─ activate the first user (UID 1000, /home/<name>), or root if no user exists
   └─ GUI event loop + PS/2 keyboard / serial (COM1) shell
```

## Fonctionnalités

- **Démarrage UEFI** : construit comme une image `BOOTX64.EFI` unique avec la cible
  `x86_64-unknown-uefi` et le crate `uefi`. Aucun chargeur d'amorçage en assembleur ni
  script d'édition de liens séparé n'est nécessaire.
- **Bureau GUI** : un bureau personnalisé dessiné directement sur un framebuffer 1280x800
  par défaut (la disposition des fenêtres, de la barre des tâches et des applications est recalculée lors
  des changements de résolution à l'exécution, et les canevas des applications sont
  automatiquement mis à l'échelle sur les petits écrans). Il utilise un thème sombre moderne
  « midnight glass » avec coins arrondis, ombres douces et couleurs d'accent par application ;
  les applications intégrées et l'assistant de compte du premier démarrage partagent la même
  palette pour les cartes, boutons, champs de saisie et listes arrondis.
  - Barre d'état supérieure : tuile arrondie logo/version RustOS, pastille de mode de souris
    (`vmmouse abs` / `PS/2 mouse`) avec point d'état et pastille d'horloge UTC CMOS RTC en
    direct (mise à jour chaque seconde).
  - Chrome de fenêtre partagé : fenêtre « midnight glass » aux coins arrondis avec ombre
    douce, icône de titre colorée par application et boutons de barre de titre arrondis
    réagissant au survol, avec une seule application active à la fois. Faire glisser la barre
    de titre déplace la fenêtre tout en conservant l'état de l'application et le texte défilé ;
    `X` la ferme et le lanceur `Apps` de la barre des tâches la rouvre. Cliquer à nouveau sur
    le bouton de l'application active dans la barre des tâches masque la fenêtre et affiche une
    discrète carte d'aide pointant vers le bouton `Apps`. Les boutons de la barre de titre
    permettent de la réduire ou de l’agrandir/restaurer ; faites glisser le
    coin inférieur droit pour la redimensionner. Double-cliquer sur la barre de titre, ou la
    faire glisser vers le haut jusqu'à ce que le pointeur atteigne le bord supérieur de
    l'écran, bascule en plein écran : la barre supérieure et la barre des tâches sont masquées, la fenêtre
    remplit l'écran et la barre de titre reste visible pour double-cliquer ou utiliser le
    bouton agrandir/restaurer et en sortir ; la sortie restaure la géométrie normale ou
    agrandie précédente.
  - Applications intégrées (ouverture et bascule depuis le lanceur `Apps` de la barre des tâches) :
    - `Terminal` : fenêtre de console texte (72x32 caractères par défaut) et shell. La molette ou Page Up/Down permet de parcourir jusqu'à 512 lignes d'historique.
      Faites glisser sur le texte pour le sélectionner ; `Ctrl+Shift+C` le copie dans le presse-papiers interne de RustOS et `Ctrl+Shift+V` le colle dans le shell.
    - `Files` : gestionnaire de fichiers graphique RSFS. Affiche le chemin du dossier
      courant, une liste avec les dossiers en premier (taille/date), et les boutons
      `Up`/`Root`/`New Folder`/`Rename`/`Copy`/`Cut`/`Paste`/`Delete`/`Refresh` plus la
      pagination. Clic pour sélectionner, double-clic (ou Entrée) pour entrer dans les
      dossiers, navigation aux flèches, Retour arrière pour remonter et raccourcis
      `Ctrl+C`/`Ctrl+X`/`Ctrl+V`/`Ctrl+R`. Chaque modification est écrite immédiatement
      dans RSFS et partagée avec le shell (les dossiers se déplacent via `Cut`/`Paste` ;
      seuls les dossiers vides peuvent être supprimés). Faites glisser un fichier ou un
      dossier sur un autre dossier pour le déplacer ; les fichiers prennent en charge
      copier/coller.
    - `Paint` : dessin au glisser-déposer de la souris sur un canevas 760x420. Palette de
      12 couleurs, pinceaux S/M/L, `Clear canvas` et `Save BMP...` (la boîte de dialogue
      d'enregistrement affiche le dossier courant et permet d'entrer/remonter dans les
      dossiers, d'aller à la racine, de paginer, de créer un dossier, de sélectionner un
      fichier et de saisir un nom ; l'image est encodée en BMP 24 bits et enregistrée dans
      RSFS, `.BMP` est ajouté si aucune extension n'est donnée, et `Saving...` s'affiche
      pendant l'enregistrement). Dans la boîte de dialogue, les flèches sélectionnent les
      éléments/naviguent dans les dossiers, Entrée ouvre/enregistre, `Ctrl+U` efface la
      saisie, Échap ferme et le dernier dossier d'enregistrement est mémorisé. Le dessin
      est conservé lors des changements d'application.
    - `Clock` : horloge analogique (aiguilles heure/minute/seconde, graduations), grande
      heure UTC numérique, date/jour de la semaine et barre de progression des secondes.
      Lit le RTC et s'actualise chaque seconde.
    - `Monitor` : résumé uptime/ticks/IRQ/paquets/mode du pointeur/tas/RAM/vidéo/CPU et
      graphiques en barres de l'activité IRQ récente de la souris et du clavier.
    - `Snake` : jeu du serpent sur grille 24x16. Flèches/WASD pour se déplacer, `P` pour
      mettre en pause, et Espace/Entrée ou le bouton `Restart` après game over. Affiche le
      score, le record et la longueur.
    - `Settings` : centre de contrôle avec quatre onglets latéraux. `Appearance` affiche les
      fonds d'écran en direct (`Midnight`, `Aurora`, `Sunset`, `Graphite`) ; `Display` change
      la résolution (avec un bouton `Auto` pour revenir au mode préféré du moniteur/pilote)
      et l'échelle d'interface (`Auto`, `100%`, `125%`, `150%`, `200%`), et affiche le GPU,
      le mode préféré et le moniteur EDID détectés ;
      `Aliases` liste, ajoute, supprime et efface les alias du shell (Entrée ajoute depuis le
      champ) ; `About` affiche les détails du compte/de la session et propose `Open Terminal`,
      `Reset wallpaper`, `Reset scale`, `Reboot` et `Shutdown`. Les changements sont
      enregistrés dans `/config/<user>` et appliqués immédiatement.
  - Barre des tâches inférieure : barre flottante aux coins arrondis affichant seulement deux
    boutons dynamiques — le bouton lanceur `Apps` et, tant qu'une fenêtre est visible, le bouton
    de l'application active (point de couleur, surbrillance au survol/clic et état actif
    allumé). `Apps` ouvre le panneau « Applications » avec une grille des sept applications
    (`Terminal`, `Files`, `Paint`, `Clock`, `Monitor`, `Snake`, `Settings`) et une rangée
    `SYSTEM` pour `Help`, `Clear`, `Reboot` et `Shutdown` ; Échap ou un clic à l'extérieur le
    ferme. Les commandes système basculent vers le terminal et exécutent la commande du shell,
    en rouvrant la fenêtre même si elle est fermée. La barre des tâches reste ancrée en bas et
    conserve au moins 100 % d'échelle avec des libellés d'au moins 16 px quelle que soit
    l'échelle de l'interface ; elle reste donc lisible et cliquable même avec `scale 50`.
  - Les cadres des applications sont rendus dans un tampon hors écran 1080x500 puis
    blittés en une fois ; le glisser copie les pixels existants, donc les mises à jour ne
    scintillent pas. Sur VMware SVGA, seule la boîte englobante des pixels modifiés est
    envoyée via `SVGA_CMD_UPDATE`, ce qui garde la saisie réactive même en 4K/5K.
- **Système de fichiers RSFS** : le système de fichiers propre à l'OS.
  - L'image disque de développement contient une partition `RustOS RSFS` (32 Mio) dans sa
    GPT ; le noyau parcourt les entrées GPT de chaque périphérique de blocs utilisable pour
    la trouver. Elle est totalement séparée de l'ESP FAT32.
  - Disposition sur disque : superbloc (magie/version/disposition `RSFS`) + table de chaîne
    de blocs (rôle FAT) + table partagée d'entrées de répertoire (512 entrées de 64 octets)
    + blocs de données. Chaque entrée stocke nom/taille/mtime/premier bloc de données (la
    chaîne de blocs vit dans la table FAT), des indicateurs (`flags` à l'octet 40 : bit 0
    utilisé, bit 1 dossier), l'ID du dossier parent (`parent` à l'octet 52, 0 pour la
    racine), le mode (`mode` à l'octet 49) et les IDs propriétaire/groupe (`uid` à l'octet
    56, `gid` à l'octet 60) dans des octets réservés du format d'origine. Les entrées plates
    des partitions v1 existantes restent naturellement compatibles comme fichiers ordinaires
    avec `parent=0` et des modes par défaut (dossiers `0755`, fichiers `0644`), et la version
    reste 1. Les fichiers vides, les gros fichiers sur plusieurs blocs et les dossiers
    imbriqués sont pris en charge.
  - Chaque entrée porte des bits de permission de style Unix et des IDs propriétaire/groupe
    (`chmod`, `chown`, `chgrp`). Les nouveaux fichiers utilisent `0644` et les nouveaux
    dossiers `0755` par défaut, appartenant au créateur ; le répertoire racine est `0755`
    `root:root` (0:0). Les contrôles de lecture/écriture et de recherche/listage/création de
    répertoire utilisent les bits propriétaire/groupe/autres, et root les contourne. Seul le
    propriétaire ou root peut `chmod`, et seul root peut changer la propriété. `ls -l` et
    `stat` affichent les permissions et IDs stockés. `format`/`mkfs` requièrent root.
  - Couche de stockage : `src/block.rs` expose à RSFS des secteurs logiques de 512 octets
    via trois backends : UEFI Block I/O (NVMe, SATA/AHCI et stockage USB exposés par le
    micrologiciel), ATA PIO legacy du maître primaire (LBA28 multisecteur
    `REP INSW/OUTSW`, pour QEMU/IDE et les chemins qui quittent Boot Services) et un
    repli natif PCIe NVMe par sondage (`src/nvme.rs`) pour les contrôleurs que le
    micrologiciel n'expose pas comme Block I/O utilisable. Les périphériques à blocs
    logiques de 512 octets, 2Kn et 4Kn sont pris en charge par un adaptateur 512 octets ;
    les supports 4Kn utilisent lecture-modification-écriture pour les mises à jour
    partielles sans changer la disposition RSFS v1. Les supports en lecture seule, les
    changements de support amovible, le vidage du cache d'écriture et les erreurs d'E/S
    sont détectés et signalés. UEFI Block I/O maintient Boot Services actif et n'est jamais
    appelé après `ExitBootServices()` ; l'ATA natif et le repli natif NVMe restent
    disponibles sur les chemins qui les terminent. Le pilote NVMe natif couvre un espace
    de noms actif et une file d'E/S par sondage par contrôleur, une taille de page de
    contrôleur de 4 Kio, une fenêtre DMA de 8 Kio, et ne prend pas en charge MSI/MSI-X,
    le mappage IOMMU ni la récupération après retrait à chaud/réinitialisation ; les
    contrôleurs ajoutés à chaud sont détectés par `storage rescan` si le pont amont
    dispose d'une fenêtre mémoire libre. Les contrôleurs déjà utilisables via Block I/O
    du micrologiciel sont laissés au micrologiciel. Aucun pilote natif de contrôleur
    AHCI/SCSI/USB n'est implémenté : ces
    périphériques dépendent donc toujours d'UEFI Block I/O du micrologiciel. À titre
    d'outil de test, compilez avec `./build.sh --features force-native-nvme` pour
    exercer le repli natif. L’entrée USB prend en charge les claviers et souris HID boot
    exposés par le micrologiciel, avec un sondage synchrone de `EFI_USB_IO_PROTOCOL` tant
    que Boot Services restent actifs. Cette voie est expérimentale et dépend de
    l’implémentation USB et HID du micrologiciel.
  - Met en cache en mémoire la table des entrées de répertoire (32 Kio) et la FAT, donc les
    recherches `ls`/`stat`/`cat` ne touchent pas le disque ; la lecture/écriture/copie de
    fichiers transfère les blocs contigus par lots multisecteurs. Le formatage/montage/
    vidage de FAT regroupe aussi les secteurs contigus, et `df` suit les blocs utilisés de
    manière incrémentale. Enregistrer/copier un `DRAW.BMP` de 1 Mio ne prend que quelques
    dizaines de millisecondes.
  - Au démarrage, RustOS sonde le stockage en lecture seule, parcourt la GPT de chaque
    périphérique et monte d'abord le volume RSFS valide du disque de démarrage (sinon un
    autre volume RSFS valide). Le générateur d'image QEMU (`scripts/mkimg.py`) prépare
    explicitement sa partition RSFS vide ; un volume physique vide ou inconnu reste intact
    et exige un `format`/`mkfs` explicite de root avant utilisation. Recréer l'image avec
    `./build.sh` conserve la partition RSFS existante.
  - Les chemins utilisent `/`, acceptent l'absolu (`/a/b`) et le relatif (`a/b`), `.`/`..`,
    et `/` initial/dupliqué, jusqu'à 127 octets. Chaque nom fait au plus 32 octets ; les
    espaces, `/`, `\`, les caractères de contrôle et les noms `.`/`..` sont rejetés.
  - Depuis le shell, on gère fichiers/dossiers avec `ls`, `cd`, `pwd`, `mkdir`, `rmdir`,
    `cat`, `save`, `append`, `rm`, `touch`, `cp`, `mv`, `stat`, `df`, `fsck` et `format`
    (`mkfs`), ou on utilise l'application GUI `Files` pour parcourir, créer des dossiers,
    renommer, copier/déplacer et supprimer, ou la boîte de dialogue `Save BMP...` de Paint
    pour choisir/créer un dossier et enregistrer sous un nom. Si la destination de
    `cp`/`mv` est un dossier existant, le nom d'origine est conservé à l'intérieur ; seuls
    les dossiers vides peuvent être `rmdir`-és (la racine, le dossier courant et ses
    ancêtres sont protégés, et `mv` refuse de déplacer un dossier dans lui-même ou un
    descendant). Écraser un fichier existant avec `save` demande d'abord `Overwrite? [y/N]`.
- **Changement de résolution** : bascule à l'exécution avec `res WxH` du shell (alias
  `resolution`) en conservant l'état des applications, en redessinant la disposition
  fenêtres/barre des tâches/terminal et en mettant à l'échelle le canevas Paint et les vues des
  applications.
  - **Résolution automatique au démarrage** : au démarrage, RustOS identifie en
    lecture seule le contrôleur PCI d'affichage, classe tous les handles UEFI GOP
    (en priorisant un timing EDID pris en charge, la présence d'EDID, la console
    principale, un mode 32bpp utilisable et une plus grande surface), extrait la
    résolution native, le fabricant, le code produit et le nom depuis
    `EdidActive`/`EdidDiscovered`, se rabat sur le mode GOP actif du micrologiciel
    si l'EDID est absent ou incompatible, et n'utilise `1280x800` qu'en dernier
    recours (largeur arrondie au multiple de 8 inférieur sous Bochs VBE). Les
    réglages manuels enregistrés dans `/config/<user>/res` restent appliqués.
  - `res` (sans argument) : affiche la résolution courante, le backend, l'état
    auto/manuel, le mode préféré, le GPU PCI/nombre de handles GOP, les infos
    EDID du moniteur et les modes disponibles.
  - `res auto` (`res reset`) : efface le réglage manuel et revient au mode
    préféré du moniteur/pilote.
  - **34 préréglages** : 640x480, 720x480, 720x576, 800x600, 832x624, 960x540, 960x640,
    1024x600, 1024x768, 1152x864, 1280x720, 1280x768, 1280x800, 1280x960, 1280x1024,
    1360x768, 1366x768, 1400x1050, 1440x900, 1600x900, 1600x1200, 1680x1050, 1920x1080,
    1920x1200, 1920x1440, 2048x1152, 2048x1536, 2560x1080, 2560x1440, 2560x1600,
    3440x1440, 3840x2160, 4096x2160, 5120x2880.
  - **Résolutions personnalisées** : tout `WxH` dans la plage 640x480..8192x8192, p. ex.
    `res 1232x776`.
  - **Chemin Bochs VBE** : `W` doit être un multiple de 8 et le framebuffer 32bpp doit tenir
    dans la mémoire vidéo (64 Mio dans les scripts de lancement) ; les modes comme 1366x768
    dont la largeur n'est pas un multiple de 8 produisent une erreur claire car QEMU VBE
    tronque la largeur aux multiples de 8 (utilisez `1360x768` ou le `1366x768` de GOP à la
    place). 64 Mio prennent en charge jusqu'à 5120x2880.
  - **Chemin VMware SVGA** : programme directement les registres d'E/S hérités BAR0 du PCI
    15ad:0405 (SVGA II) `SVGA_REG_ENABLE`, `SVGA_REG_WIDTH/HEIGHT` et `PITCHLOCK`. Après
    l'initialisation de la FIFO BAR2, tout mode linéaire 32bpp qui tient dans 64 Mio de VRAM
    et respecte les limites `svga.maxWidth`/`maxHeight` peut être basculé immédiatement, y
    compris les 34 préréglages et des `WxH` arbitraires comme 1366x768 ou 5120x2880. Comme
    l'hôte VMware ne balaie pas la VRAM en continu, après le dessin du framebuffer les
    commandes `SVGA_CMD_UPDATE` des régions modifiées sont mises en file et soumises avec
    `SVGA_REG_SYNC`. Les variantes SVGA3 dont la FIFO est à base de GMR ne sont pas forcées ;
    elles retombent sur UEFI GOP.
  - **Chemin UEFI GOP (matériel réel)** : seuls les modes linéaires 32bpp RGBX/BGRX annoncés
    par le micrologiciel peuvent être sélectionnés ; `res` liste les modes réellement
    disponibles. Comme les Boot Services restent actifs, `SetMode` à l'exécution fonctionne
    alors que ce serait impossible après `ExitBootServices`. Autour des appels à
    l'exécution, les GDTR/IDTR d'origine du micrologiciel et les sélecteurs de segment sont
    restaurés, puis le GDT/IDT/segments du noyau sont remis en place. Comme `SetMode` du
    micrologiciel peut perturber PIC/PIT/APIC, les timers/IRQ sont réarmés après l'appel.
  - Sur les petites résolutions (640x480, 800x600, etc.) les glyphes sont réduits, et au-delà
    de 1280x800 la fenêtre, la barre supérieure, la barre des tâches, la police bitmap, le
    curseur et le canevas fixe 1080x500 s'agrandissent proportionnellement selon
    `min(w / 1280, h / 800)` avec un plancher de 100 % (avec mappage inverse des coordonnées
    de la souris et échelle entière de police/curseur plafonnée pour que la barre des tâches
    tienne toujours), afin que Files/Paint/Clock/Monitor/Snake restent utilisables de 640x480
    à 4K/5K. La barre des tâches elle-même ne descend jamais sous 100 % et utilise des
    libellés d'au moins 16 px ; réduire l'échelle de l'interface (y compris `scale 50`) ne peut
    donc pas la pousser hors écran ni la rendre difficile à cliquer ; le panneau Applications
    se réduit aussi pour tenir sur les petits écrans.
  - **Commande d'échelle d'interface** : `scale` affiche l'échelle effective (auto ou
    manuelle), la résolution et les multiplicateurs police/curseur ; `scale 150`, `scale 1.5`
    ou `scale 200%` fixe une échelle manuelle dans la plage 50–400 % (0.5–4.0), et
    `scale auto` (`scale reset`) revient à l'échelle automatique. Le réglage est enregistré
    par utilisateur dans `/config/<user>/scale` et rechargé au démarrage et après `su`.
  - Pour vérifier le chemin GOP sans matériel réel, compilez avec
    `./build.sh --features force-gop` ; même dans QEMU cela saute VBE et utilise la
    commutation de mode à l'exécution de l'UEFI GOP.
- **Réglage de l'horloge** : règle directement le CMOS RTC avec
  `date set YYYY-MM-DD HH:MM:SS` ou `settime` (`HH:MM:SS` seul conserve la date) ; vérifie
  l'UTC courant avec `date`/`time`. L'horloge affichée par l'OS (barre d'état/application
  Clock/`date`/horodatages RSFS) est décalée par rapport au RTC matériel de
  `CLOCK_OFFSET_SECS` dans `src/rtc.rs`, actuellement `-60` secondes (une minute de retard).
  `date set` écrit le RTC pour que l'heure saisie apparaisse sous l'horloge affichée
  (décalée).
- **Console personnalisée** : dessine une police bitmap (8x8, échelle 2x) directement dans
  le framebuffer linéaire 32bpp UEFI GOP (gère RGBX/BGRX automatiquement). Conserve une
  grille de caractères pour redessiner proprement le texte après déplacement/masquage de la
  fenêtre. Prend en charge le défilement, le retour arrière et le retour à la ligne.
- **Souris** : décodeur de paquets 3 octets de souris PS/2 (IRQ12) + mode de coordonnées
  absolues `vmmouse` de QEMU + curseur flèche logiciel dessiné directement sur le
  framebuffer (sauvegarde/restauration des pixels). Revient automatiquement au mouvement
  relatif PS/2 si `vmmouse` est absent ; les deux chemins pilotent les clics/glissers GUI
  via le même état `mouse::BUTTONS`.
- **Optimisations de performances** : les builds release utilisent `opt-level=3` + fat LTO +
  `codegen-units=1`. Les glyphes du framebuffer copient des tampons de ligne par ligne
  (`rep movsd`/`rep stosd`), le texte du canevas est écrit par plages, et le blit mis à
  l'échelle utilise des pas en virgule fixe pour éliminer la division entière. La boucle
  d'événements ne redessine le curseur que lorsqu'un mouvement de souris est en attente,
  donc l'état inactif ne provoque aucune mise à jour de l'affichage hôte.
- **Interruptions propres** : GDT/TSS (IST double faute), IDT, tous les gestionnaires
  d'exceptions x86 et la gestion des IRQ parasites.
- **Timer** : PIT 100 Hz incrémente `ticks` ; `uptime` affiche le temps écoulé depuis le
  démarrage.
- **Clavier** : initialisation PS/2 i8042 (IRQ1 + traduction set2→set1 + balayage activé),
  disposition US, Shift/Verr. Maj, Retour arrière, Ctrl+C (Ctrl gauche/droit) et Entrée/
  Slash du pavé numérique.
- **Édition du shell** : historique des commandes ↑/↓ (16 entrées, y compris `ESC[A/B` en
  série), complétion des commandes par Tab.
- **Alias du shell** : définissez des alias persistants avec `alias nom=commande` (ou
  `alias nom commande`), listez/consultez-les avec `alias [NAME]` et supprimez-les avec
  `unalias NAME...` ou `unalias -a`. Les alias s'étendent aux positions de commande (début de
  ligne et après `;` ou `|`), suivent les alias chaînés avec protection contre les boucles,
  conservent les arguments suivants et participent à la complétion Tab. Ils sont stockés par
  utilisateur dans `/config/<user>/aliases` et chargés au démarrage et après `su`.
- **Deux chemins d'entrée** : clavier PS/2 et série COM1.
- **Sondes matérielles** : `cpu` (CPUID), `disk`/`storage [list|rescan|select N]`
  (périphériques de blocs, backend/bus, taille de secteur, capacité, rôle démarrage/données,
  motifs d'omission et sélection RSFS), `date` (CMOS RTC UTC), `memmap` (carte mémoire
  UEFI détaillée). Le RTC vérifie l'indicateur de
  mise à jour en cours (UIP) avant/après la lecture et n'accepte que deux instantanés
  consécutifs identiques, évitant les lectures erronées ponctuelles aux limites de
  minute/seconde.
- **Allocateur de tas** : tas BSS statique de 2 Mio (`linked_list_allocator`).
- **Écran de panique** : imprime le message de panique à l'écran et en série, puis s'arrête.
- **Contrôle de l'alimentation** : `reboot` (ACPI 0xCF9 + réinitialisation 8042, repli par
  triple faute), `shutdown` / `shutdown -now` (ACPI S5).

## Prérequis

- Rust **nightly** (utilise `abi_x86_interrupt`) + cible `x86_64-unknown-uefi` (sélectionnée
  automatiquement par `rust-toolchain.toml`)
- `qemu-system-x86_64` et `edk2-ovmf` (micrologiciel UEFI OVMF), `python3`
  - Arch : `sudo pacman -S qemu-system-x86 edk2-ovmf python`

## Compilation

```sh
./build.sh            # compilation dev (optimisation par défaut opt-level = 2)
./build.sh --release  # compilation release
# -> target/esp/EFI/BOOT/BOOTX64.EFI
# -> target/rustos-efi.img  (GPT + FAT32 ESP + RSFS partition, 67 MiB)
```

Tests de stockage (matrice QEMU/OVMF) : `python3 scripts/test_storage.py [TEST ...]`
— `python3 scripts/test_storage.py --list` affiche la liste des cas. Les cas
`native_nvme_512`, `native_nvme_4kn` et `native_nvme_hotplug` compilent un EFI
debug séparé avec `--features force-native-nvme` (ou utilisent
`RUSTOS_NATIVE_NVME_EFI`) et vérifient le repli natif après
`ExitBootServices()`, y compris la détection de branchement à chaud via
`storage rescan`.

### Paquet VMware / ISO de démarrage UEFI

```sh
./build.sh --release
./scripts/mkvmware.sh
# -> target/vmware/RustOS/RustOS.vmx   (VMware Workstation UEFI VM)
# -> target/vmware/RustOS/RustOS.vmdk  (IDE monolithicSparse disk)
# -> target/rustos.iso                (UEFI El Torito boot ISO)
# -> target/vmware/RustOS/RustOS.iso   (ISO copy)
```

- `scripts/mkvmware.sh` convertit `target/rustos-efi.img` en VMDK `adapter_type=ide` avec
  `qemu-img` et écrit le VMX. Le paquet attache le VMDK à `ide0:0`, car ce chemin utilise le
  backend ATA PIO hérité sans dépendre d’UEFI Block I/O ni de maintenir Boot Services actif.
  Le micrologiciel VMware peut aussi exposer des disques SATA, NVMe ou SCSI via UEFI Block
  I/O selon le contrôleur virtuel et la version du micrologiciel, mais ce chemin dépend du
  micrologiciel et n’est pas vérifié pour ce paquet ; si aucun disque n’est détecté, vérifiez
  `disk`/`storage` et attachez-le à `ide0:0`. Un repli natif NVMe existe pour les
  contrôleurs non exposés par le micrologiciel, mais le NVMe VMware reste non vérifié et
  les pilotes natifs AHCI/SCSI ne sont pas implémentés.
- `scripts/mkefiiso.py` construit une image de démarrage El Torito FAT16 de 4 Mio contenant
  `EFI/BOOT/BOOTX64.EFI` et crée l'ISO via le `mkisofs` fourni par VMware (ou le
  `mkisofs`/`genisoimage`/`xorriso` du système), puis corrige l'ID de plateforme El Torito
  en EFI (`0xEF`). L'ISO n'a pas de partition RSFS, donc le démarrage affiche
  `[warn] RSFS: RSFS is not mounted` et les commandes de fichiers sont indisponibles, mais
  le shell et le bureau GUI fonctionnent normalement.
- **Utilisation avec VMware Workstation** : ouvrez `target/vmware/RustOS/RustOS.vmx` et
  mettez sous tension (`vmrun start target/vmware/RustOS/RustOS.vmx gui`). Le micrologiciel
  est UEFI, la mémoire 512 Mio, le disque VMDK IDE, la VRAM 64 Mio, `svga.maxWidth=5120` /
  `svga.maxHeight=2880` ; le journal série va dans `serial.log` dans le dossier de la VM.
  Démarrer avec le backend natif VMware SVGA II prend en charge les 34 préréglages et les
  `res WxH` personnalisés même après `ExitBootServices` (y compris 1366x768, 3840x2160 et
  5120x2880). Dans un environnement de test (Workstation 26), l'affichage VNC/hôte, le
  rafraîchissement complet après changement de mode, le clic/glisser vmmouse, la
  création/navigation/saisie de nom dans la boîte de dialogue d'enregistrement de Paint et
  la disposition réduite 640x480 ont été vérifiés.
- **Démarrage depuis l'ISO seule** : lors de la création d'une nouvelle VM dans VMware,
  réglez le micrologiciel sur UEFI et attachez `target/rustos.iso` (ou le `RustOS.iso` du
  paquet) au CD/DVD. Sans disque séparé, RSFS avertit et le shell/GUI démarrent sans
  stockage persistant ; utilisez le VMDK/VMX pour des fichiers persistants.
- **Sans tête/VNC** : VNC est désactivé dans le VMX par défaut. Pour voir l'écran via VNC,
  ajoutez `RemoteDisplay.vnc.enabled = "TRUE"` et `RemoteDisplay.vnc.port = "5901"` au VMX.

## Exécution

```sh
./run.sh       # headless: serial console attached to the terminal
./run-gui.sh   # GUI window (1280x800 desktop, serial also attached to terminal)
```

`run.sh` / `run-gui.sh` localisent les `OVMF_CODE` / `OVMF_VARS` du système et démarrent
`target/rustos-efi.img` avec `-machine pc` + `-vga std` + `-global VGA.vgamem_mb=64`
(64 Mio de mémoire vidéo prennent en charge jusqu'à 5120x2880). `run-gui.sh` ouvre une
fenêtre GTK sur X11/XWayland (`GDK_BACKEND=x11`) ; vmmouse transmet le pointeur hôte en
coordonnées absolues, donc aucune capture du pointeur n'est nécessaire.
`-display gtk,show-menubar=off,zoom-to-fit=off` et `GDK_SCALE=1`/`GDK_DPI_SCALE=1`
désactivent la barre de menus et la mise à l'échelle de l'hôte, afin qu'une résolution qui
tient sur le moniteur hôte (p. ex. 1920x1080) corresponde pixel par pixel à la taille de la
fenêtre GTK et au framebuffer invité. Les résolutions plus grandes que le moniteur hôte
basculent toujours correctement dans l'invité, mais une partie de la fenêtre peut dépasser
de l'écran. En mode GUI, le clavier PS/2 et l'entrée série arrivent tous deux dans le même
shell.

## Commandes du shell

| Commande | Description |
|---|---|
| `help [TOPIC]` | Aide groupée (`all`, `shell`, `files`, `text`, `system`, `users` ou `COMMAND` ; thèmes `pipes`, `redirect`, `terminal`) |
| `clear` | Efface l'écran |
| `echo TXT` | Affiche TXT (`-n`, `-e`, `-E` pris en charge) |
| `info` | Infos système/CPU/framebuffer/souris/interruptions |
| `mem` | Résumé de la carte mémoire UEFI |
| `memmap` | Carte mémoire UEFI détaillée (base/pages/taille/type) |
| `cpu` | CPUID : vendeur/marque/famille/modèle/fonctions/hyperviseur |
| `disk` | Affiche le diagnostic des périphériques de blocs (backend/bus, modèle, capacité, taille de bloc, rôle, état d'omission/RSFS) |
| `storage [list\|rescan\|select N]` | Affiche le rapport de stockage, relance après changement de support amovible ou sélectionne le périphérique N |
| `date` | Heure actuelle du CMOS RTC (UTC) |
| `date set YYYY-MM-DD HH:MM:SS` | Règle l'heure du CMOS RTC (`HH:MM:SS` seul autorisé) |
| `settime YYYY-MM-DD HH:MM:SS` | Règle l'horloge (identique à `date set`) |
| `time` | Alias de `date` |
| `res` | Affiche la résolution courante, l'état auto/manuel, le mode préféré et les modes pris en charge |
| `res auto` | Suit le mode préféré du moniteur/pilote (efface `/config/<user>/res` ; alias `res reset`) |
| `res WxH` | Change la résolution à l'exécution (34 préréglages ou personnalisée 640x480..8192x8192) |
| `resolution WxH` | Alias de `res` |
| `scale [PCT\|auto\|reset]` | Affiche ou fixe l'échelle d'interface (`auto`/`reset`, `50..400`, `0.5..4.0` ou `150%` ; enregistré dans `/config/<user>/scale`) |
| `alias [NAME[=VALUE]]` | Liste les alias, affiche `NAME` ou définit/remplace un alias persistant (accepte aussi `alias NAME VALUE` ; enregistré dans `/config/<user>/aliases`, jusqu'à 64 alias) |
| `unalias NAME...` | Supprime un ou plusieurs alias (`-a` les efface tous ; enregistré dans `/config/<user>/aliases`) |
| `ls [OPTION...] [PATH...]` | Liste des dossiers RSFS (défaut : dossier courant ; `-l` affiche permissions/propriétaire/groupe/taille/date, plus `-a`, `-h`, `-R`, `-F`, ...) |
| `cd PATH` | Change le dossier courant (`.`/`..`/chemins absolus/relatifs) |
| `pwd` | Affiche le chemin absolu du dossier courant |
| `mkdir [-p] PATH...` | Crée des dossiers (`-p` crée aussi les parents manquants ; plusieurs chemins acceptés) |
| `rmdir PATH...` | Supprime des dossiers vides (`-p` supprime aussi les parents ; refuse la racine, le dossier courant et les ancêtres) |
| `cat [PATH...]` | Affiche des fichiers RSFS (sans opérande, lit l'entrée de pipeline/redirection) |
| `save PATH TEXT...` | Crée un fichier texte dans RSFS (demande avant d'écraser) |
| `append PATH TEXT...` | Ajoute du texte à un fichier RSFS |
| `rm PATH...` | Supprime des fichiers RSFS (`-r` supprime récursivement les dossiers en protégeant racine/dossier courant/ancêtres ; `-f` ignore les fichiers absents) |
| `touch PATH...` | Crée des fichiers vides s'ils manquent ; actualise l'horodatage des existants (`-c` saute la création) |
| `cp [OPTION...] SRC... DST` | Copie des fichiers RSFS (`-r`/`-R`/`-a` copient les dossiers, `-p` conserve mode/propriétaire, `-n` n'écrase pas ; DST dossier = copie dedans ; fichier = écrase) |
| `mv [OPTION...] SRC... DST` | Renomme/déplace des fichiers ou dossiers RSFS (`-n`, `-v` ; DST dossier = déplace dedans ; un dossier ne peut aller dans lui-même ou un descendant) |
| `stat [OPTION...] PATH...` | Affiche les métadonnées de l'entrée RSFS (type/taille/blocs/mode/propriétaire/groupe/mtime ; `-c FORMAT` pour une sortie personnalisée) |
| `df` | Affiche l'utilisation de RSFS (blocs de 1K par défaut ; `-h`, `-m` ; monté sur `/`) |
| `fsck` | Vérification d'intégrité RSFS (chaînes/tailles/fuites/liens croisés/parents de dossier) |
| `format` | Formate RSFS (root uniquement ; efface tous les fichiers) |
| `mkfs` | Alias de `format` (root uniquement) |
| `ticks` | Ticks du timer depuis le démarrage |
| `uptime` | Temps écoulé depuis le démarrage |
| `sleep N...` | Attend selon les ticks du PIT (suffixes `s`/`m`/`h`/`d` et décimales, max 60 s, inactif avec `hlt`) |
| `history` | Affiche l'historique des commandes (16 entrées ; ↑/↓ les rappellent) |
| `sudo COMMAND...` | S'authentifie avec le mot de passe root et exécute une commande en root (cache 15 minutes par UID ; `sudo su root` garde une session root) |
| `su [USER]` | Change de compte (un autre compte non root exige son mot de passe ; `su root` direct refusé aux non root ; recharge `/config`) |
| `useradd [-m] [-u UID] [-g GID] NAME` | Ajoute un compte verrouillé (root uniquement ; `-m` crée `/home/NAME`) |
| `passwd [USER]` | Change son propre mot de passe (root peut changer n'importe quel compte ; un non root doit saisir l'actuel) |
| `id [USER]` / `whoami` / `groups [USER]` | Affiche les IDs de compte, le nom d'utilisateur ou le groupe |
| `reboot` | Redémarre (réinitialisation ACPI/8042, repli par triple faute) |
| `shutdown` / `shutdown -now` | Éteint via ACPI S5 |
| `halt` | Arrête le CPU |
| `crash` | Provoque une panique du noyau (démo) |

Le shell fournit aussi des commandes compatibles GNU coreutils. Les commandes shell
existantes qui partagent un nom — `cat`, `cp`, `date`, `df`, `echo`, `ls`, `mkdir`, `mv`,
`pwd`, `rm`, `rmdir`, `sleep`, `stat`, `time`, `touch`, `uptime` — s'exécutent via les
implémentations coreutils.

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

Les commandes compatibles avec GNU coreutils sont intégrées au noyau Rust `no_std` sous `src/coreutils/`. La compatibilité varie selon les commandes et leurs options. Les fonctions absentes de l\'environnement bare metal, comme le contrôle des processus, les liens symboliques, les fichiers spéciaux et les contextes SELinux, ne sont pas disponibles.

Au premier démarrage avec un volume RSFS vierge, ou lorsque `/etc/passwd` est absent, l’assistant initial demande un mot de passe root et sa confirmation, un nom d’utilisateur et un mot de passe utilisateur avec confirmation (Tab/Entrée déplacent entre les champs ; les mots de passe sont masqués et doivent faire au moins 4 caractères). Le nom d’utilisateur fait 1–24 caractères ASCII parmi lettres, chiffres, `_` ou `-`, doit commencer par une lettre ou un chiffre et ne peut pas être `root`. Les comptes et les empreintes salées par compte (SHA-256 avec 1024 itérations) sont enregistrés dans `/etc/passwd` (mode `0600`, propriétaire `root:root`). Le premier utilisateur est créé avec UID/GID 1000 et `/home/<nom>` (`0700`), et le système démarre dans la session et le dossier personnel de cet utilisateur (ou en root si aucun compte UID 1000 n’existe). `sudo COMMANDE [ARGS...]` s’authentifie avec le mot de passe root et exécute une commande en root ; une authentification réussie est mémorisée 15 minutes pour cet UID. `sudo su root` (ou `sudo su`) ouvre une session root persistante, tandis que `su root` direct est refusé aux utilisateurs non root. `su [USER]` change de compte, exige le mot de passe du compte cible lors d’un passage à un autre compte non root et recharge les réglages `/config` de cet utilisateur ; root peut changer sans mot de passe. Ajoutez des comptes avec `sudo useradd [-m] [-u UID] [-g GID] NAME` (root uniquement ; les UID/GID sont attribués automatiquement à partir de 1000, le GID vaut l’UID par défaut et `-m` crée `/home/NAME` en mode `0700`) ; les nouveaux comptes restent verrouillés (`!`) jusqu’à la définition d’un mot de passe avec `sudo passwd NAME`. `passwd [USER]` change le mot de passe du compte courant ou, pour root, de n’importe quel compte ; un utilisateur non root modifiant un mot de passe existant doit d’abord saisir l’actuel, et les mots de passe doivent faire au moins 4 caractères. `id [USER]`, `whoami`, `groups [USER]`, `who`, `users` et `logname` affichent le compte actif ou consultent un compte local. Les réglages par utilisateur sont enregistrés sous `/config/<utilisateur>` (`/config` est `0755` `root:root`, chaque dossier utilisateur `0700` appartient à cet utilisateur et les fichiers sont `0600`), dont la résolution (`res`), l’échelle d’interface (`scale`, `scale [auto|50..400|0.5..4.0]`), le fond d’écran (`wallpaper`), les alias du shell (`aliases`, un `name=command` par ligne), l’historique du shell (`history`) et le presse-papiers interne du terminal (`clipboard`) ; ils sont chargés au démarrage et après un changement de compte avec `su`, et la plupart peuvent aussi être modifiés dans l’application `Settings`. RSFS stocke par entrée des bits de permission de style Unix et des IDs propriétaire/groupe (nouveaux fichiers `0644`, nouveaux dossiers `0755`, propriété du créateur ; répertoire racine `0755` `root:root`), applique les bits de lecture/écriture propriétaire/groupe/autres et les contrôles de recherche/listage/création de répertoire aux opérations de fichier, et laisse root contourner ces contrôles. Le propriétaire (ou root) peut changer le mode avec `chmod` ; seul root peut changer la propriété avec `chown`/`chgrp` ; `format`/`mkfs` requièrent aussi root. Il s’agit d’un contexte de compte dans le noyau, sans isolation des processus ni frontière de sécurité contre le code du noyau ou l’accès physique au disque.

`grep` prend en charge les expressions régulières de base (`.`, `*`, `^`, `$`) et des
options courantes comme `-i`, `-v`, `-n`, `-c`, `-l`, `-F`, `-x` et `-w`. `tr` prend en
charge les plages d'octets, la traduction, la suppression et la compression ; `tee` écrit
l'entrée de pipeline dans des fichiers RSFS. `join` combine deux fichiers sur un champ clé,
`split` écrit des morceaux dans RSFS, et `dd` prend en charge `if=`, `of=`, `bs=`,
`count=` et `skip=`.

La sortie d'une commande peut être envoyée dans la suivante par un pipeline :
`cat notes.txt | sort | uniq` ou `echo hello world | wc`. Les commandes texte sans opérande
de fichier lisent l'entrée du pipeline. Le shell prend aussi en charge la redirection RSFS :
`ls -l > out.txt`, `echo more >> out.txt`, `wc -l < out.txt` (utilisable aussi avec des
pipelines : `cat a.txt | sort > sorted.txt`). Les `|`, `<` et `>` entre guillemets sont
traités comme des caractères ordinaires.

## Arborescence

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

## Licence

RustOS est un logiciel libre : vous pouvez le redistribuer et/ou le modifier selon les termes de la GNU General Public License publiée par la Free Software Foundation, version 3 de la licence ou (à votre choix) toute version ultérieure.

Voir [LICENSE](LICENSE) pour le texte complet de GPL-3.0-or-later. Les commandes compatibles GNU coreutils sont des implémentations Rust fondées sur le comportement et les algorithmes de GNU coreutils (Copyright © Free Software Foundation, Inc.) et sont distribuées sous la même licence.
