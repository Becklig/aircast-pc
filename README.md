# AirCast PC

**Partage d'écran PC à PC sur le réseau local**, écrit en Rust avec une interface graphique native (egui / eframe).  
AirCast PC est prévu pour **Windows** et **Linux** : un PC diffuse son écran, l'autre le regarde en direct, sans compte, sans serveur et sans passer par Internet.

> AirCast PC n'est pas compatible avec le protocole AirPlay d'Apple. C'est un outil indépendant de miroir d'écran pour le réseau local.

| Partager mon écran | Regarder un écran |
| --- | --- |
| ![Onglet Partager mon écran](docs/screenshot-partage.png) | ![Onglet Regarder un écran](docs/screenshot-regarder.png) |

## Fonctionnalités

- Deux onglets : **Partager mon écran** (hôte) et **Regarder un écran** (spectateur).
- Capture d'un écran précis (multi-écrans), sous Windows (DXGI) et Linux (X11, KDE/GNOME Wayland via PipeWire et le portail du bureau).
- Réglages de diffusion : fluidité de **5 à 30 images/s**, qualité JPEG de **30 à 90 %**, résolution maximale (960, 1280, 1600, 1920 px ou originale), port TCP.
- Code de sécurité à **6 chiffres**, régénérable, et adresse locale copiable en un clic.
- Plusieurs spectateurs simultanés, chacun recevant toujours la dernière image disponible.
- Les images identiques ne sont pas réenvoyées : un écran statique ne consomme presque rien.
- Statistiques en direct : images/s, débit (kb/s), résolution, nombre de spectateurs.
- Affichage **plein écran** (bouton, double-clic, `F11`, sortie avec `Échap`).
- **Mises à jour intégrées** : AirCast PC vérifie discrètement au démarrage si une nouvelle version est publiée sur GitHub ; le bouton **Mises à jour** du bandeau permet de la télécharger et de l'installer.
- Messages d'erreur et interface entièrement en français.
- Un seul exécutable, sans dépendance à un navigateur ni à Electron.

## Téléchargement et installation

Les paquets sont publiés dans la page [Releases](../../releases) du dépôt.

| Système | Fichier | Installation |
| --- | --- | --- |
| Windows 10/11 x64 | `AirCast-PC-*-Windows-x64-Setup.exe` | Lancez l'installateur, puis l'application depuis le menu Démarrer ou le bureau. Installation par utilisateur, sans droits administrateur. |
| Windows 10/11 x64 | `AirCast-PC-*-Windows-x64-portable.exe` | Aucune installation : lancez directement l'exécutable. |
| Debian / Ubuntu / Linux Mint | `aircast-pc_*_amd64.deb` | `sudo apt install ./aircast-pc_*_amd64.deb` |
| Fedora / RHEL / openSUSE | `aircast-pc-*-1.x86_64.rpm` | `sudo dnf install ./aircast-pc-*-1.x86_64.rpm` (ou `sudo zypper install ./aircast-pc-*.rpm`) |
| Toutes distributions Linux x64 | `AirCast-PC-*-Linux-x86_64.AppImage` | `chmod +x AirCast-PC-*.AppImage` puis lancez-le. |

Après installation sous Linux, l'application apparaît sous le nom **AirCast PC** dans le menu des applications.

## Mises à jour

AirCast PC contacte GitHub au démarrage pour comparer sa version à la dernière version publiée (aucune donnée personnelle n'est envoyée). Le bouton **Mises à jour** du bandeau s'illumine lorsqu'une version plus récente est disponible ; il ouvre un panneau qui présente les nouveautés et propose de télécharger la mise à jour :

- **Windows (installateur)** : l'installateur de la nouvelle version est téléchargé, lancé silencieusement après la fermeture d'AirCast PC, puis l'application redémarre.
- **Windows (version portable)** : l'exécutable est remplacé par la nouvelle version, puis AirCast PC redémarre.
- **Linux (AppImage)** : l'AppImage est remplacée par la nouvelle version, puis AirCast PC redémarre.
- **Linux (.deb / .rpm)** : le paquet adapté à la distribution est téléchargé dans votre dossier de téléchargements et les instructions d'installation sont affichées.

La vérification et le téléchargement utilisent `curl` (présent sur Windows 10/11 et sur la plupart des distributions Linux), avec repli sur PowerShell ou `wget`. Pour installer la toute première version disposant du bouton de mise à jour, installez manuellement la version 1.1.0 une fois depuis la page des releases.

<img src="docs/screenshot-mise-a-jour.png" alt="Panneau de mise à jour" width="640">

## Utilisation rapide

1. **Sur le PC à partager** : ouvrez AirCast PC, onglet **Partager mon écran**.
   - Choisissez l'écran à partager, la fluidité, la qualité, la résolution maximale et le port (47800 par défaut).
   - Cliquez sur **Démarrer le partage**.
   - Relevez le **code de sécurité** à 6 chiffres et l'**adresse** affichée (par exemple `192.168.1.20:47800`).
   - Sous Linux Wayland, le bureau peut demander l'autorisation de partager l'écran : acceptez-la.
2. **Sur l'autre PC** (sur le même réseau local) : ouvrez AirCast PC, onglet **Regarder un écran**.
   - Saisissez l'adresse affichée (le port `:47800` peut être omis s'il s'agit du port par défaut) et le code de sécurité.
   - Cliquez sur **Se connecter**. L'image apparaît dès que l'écran partagé change.
3. **Plein écran** : bouton **Plein écran (F11)** ou double-clic sur la vidéo. `F11` ou `Échap` en sortent ; `Échap` met également fin à la connexion.

### Remarques utiles

- Si le port demandé est déjà occupé, l'hôte essaie automatiquement les 4 ports suivants et affiche le port réellement utilisé.
- Les réglages de capture ne sont modifiables que lorsque le partage est arrêté.
- Le partage s'arrête et libère le port dès que vous cliquez sur **Arrêter le partage** ou fermez l'application.

## Pare-feu

- **Windows** : au premier lancement, autorisez `aircast-pc.exe` sur les **réseaux privés** (le port TCP 47800 en entrée suffit pour l'hôte). Le pare-feu peut aussi demander une autorisation sur le PC spectateur pour le trafic sortant.
- **Linux** : si un pare-feu local est actif (firewalld, ufw…), ouvrez le port TCP utilisé, par exemple :
  ```bash
  sudo firewall-cmd --add-port=47800/tcp
  # ou
  sudo ufw allow 47800/tcp
  ```
- Les deux PC doivent être sur le même réseau local (Wi-Fi ou Ethernet). Certains réseaux d'entreprise ou Wi-Fi « invités » isolent les clients entre eux : le partage ne fonctionnera pas dans ce cas.

## Sécurité

- L'accès au flux est protégé par un code à 6 chiffres (généré aléatoirement au démarrage, régénérable avant de démarrer le partage). Une mauvaise tentative est ralentie de 350 ms côté hôte.
- **Le flux n'est pas chiffré** et le code est transmis en clair sur le réseau local. N'utilisez AirCast PC que sur un **réseau de confiance** et ne communiquez le code qu'à des personnes de confiance.
- Le serveur écoute sur toutes les interfaces locales : n'exposez pas le port sur Internet.

## Dépannage

| Problème | Pistes |
| --- | --- |
| « Connexion impossible » | Vérifiez que le partage est démarré, que l'adresse et le port sont bons, que le pare-feu autorise le port, et que les deux PC sont sur le même réseau. |
| « Code de sécurité incorrect » | Relisez le code affiché sur le PC hôte ; il change si vous cliquez sur **Régénérer** ou relancez le partage. |
| Capture impossible sous Linux Wayland | Installez `xdg-desktop-portal` et le portail de votre bureau (`xdg-desktop-portal-kde`, `xdg-desktop-portal-gnome`, `xdg-desktop-portal-wlr`…), reconnectez-vous, puis relancez le partage. En cas de doute, testez avec `aircast-pc --probe`. |
| Capture noire | Sous Wayland, vérifiez que l'autorisation de partage a bien été accordée dans la fenêtre du portail. Sous Windows, un jeu ou une application en plein écran exclusif peut gêner la capture ; essayez le mode fenêtré. |
| Le spectateur ne voit rien | L'hôte n'envoie une image que lorsque l'écran change : bougez la souris sur le PC partagé. |
| Le flux s'interrompt après quelques secondes sans mouvement | Ce bogue de la version 1.0.0 est corrigé dans la version 1.1.0 : installez la mise à jour. |
| La mise à jour ne se lance pas | Vérifiez la connexion Internet et que `curl` (ou PowerShell sous Windows) est disponible, puis réessayez ; vous pouvez aussi télécharger le paquet manuellement depuis la page des releases. |
| Écran HDR | Les captures HDR ne sont pas prises en charge ; désactivez le HDR sur l'écran partagé si l'image reste noire. |

## Ligne de commande

```text
aircast-pc                 Lance l'interface graphique
aircast-pc --help          Affiche l'aide
aircast-pc --version       Affiche la version
aircast-pc --probe [png]   Teste la capture de l'écran principal et l'enregistre en PNG (défaut : probe.png)
```

`--probe` est utile pour vérifier que la capture d'écran fonctionne sur une machine (notamment sous Linux Wayland) sans ouvrir l'interface.

## Compiler depuis les sources

Prérequis :

- **Rust 1.95 ou plus récent** (édition 2021).
- Sous Linux : les paquets de développement `pipewire` (pkg-config `libpipewire-0.3`), `libxcb`, `libxau`, un compilateur C et `pkg-config` (nécessaires pour `xcap`). Par exemple :
  ```bash
  # Fedora
  sudo dnf install gcc pkgconf-pkg-config pipewire-devel libxcb-devel libXau-devel
  # Debian / Ubuntu
  sudo apt install build-essential pkg-config libpipewire-0.3-dev libxcb1-dev libxau-dev
  ```

Compiler et lancer sous Linux :

```bash
cargo build --release
./target/release/aircast-pc
```

Lancer les tests (protocole, encodage JPEG, hôte/spectateur de bout en bout, etc.) :

```bash
cargo test
```

Un test optionnel de rendu hors écran de l'interface (nécessite un backend Vulkan, par exemple Mesa lavapipe) génère des captures des cinq écrans principaux dans `target/ui-shots` :

```bash
cargo test render_ui_screenshots -- --ignored
```

### Compilation croisée Windows depuis Linux

L'exécutable Windows x64 se compile sans machine Windows, avec :

- la cible Rust `x86_64-pc-windows-gnu` (`rustup target add x86_64-pc-windows-gnu`) ;
- [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) et [Zig](https://ziglang.org/) (utilisés comme éditeur de liens et comme compilateur de ressources pour l'icône) ;
- [NSIS](https://nsis.sourceforge.io/) (`makensis`) pour l'installateur.

```bash
export PATH="/chemin/vers/zig:$PATH"
cargo zigbuild --target x86_64-pc-windows-gnu --release
```

L'exécutable obtenu est `target/x86_64-pc-windows-gnu/release/aircast-pc.exe`. Les ressources Windows (icône et informations de version) sont compilées par `build.rs` via `zig rc`, avec repli sur `windres` si `zig` est absent.

### Construire tous les paquets

Le script `scripts/build-release.sh` construit l'exécutable Linux, puis (si les outils sont présents) les paquets `.deb`, `.rpm`, `.AppImage`, ainsi que l'installateur et le portable Windows :

```bash
export VERSION=1.1.0
export PKG_CONFIG_PATH=/chemin/vers/pipewire/lib/pkgconfig   # si nécessaire
export ZIG=/chemin/vers/zig
export PATH="/chemin/vers/cargo-zigbuild:$PATH"
export NFPM=/chemin/vers/nfpm
export APPIMAGETOOL=/chemin/vers/appimagetool
export MAKENSIS=/chemin/vers/makensis
./scripts/build-release.sh
```

Les fichiers sont déposés dans `dist/` avec un récapitulatif `SHA256SUMS.txt`. Le script accepte aussi `--linux-only` ou `--windows-only`. Sans outil de packaging, il construit seulement ce qui est disponible et affiche un avertissement.

## Architecture du projet

```text
.
├── Cargo.toml / Cargo.lock     Manifeste et dépendances
├── build.rs                    Ressources Windows (icône, version)
├── src/
│   ├── main.rs                 Point d'entrée, options --help/--version/--probe
│   ├── app.rs                  Interface graphique egui (thème sombre, 2 onglets)
│   ├── protocol.rs             Protocole binaire AirCast (hello, trames JPEG)
│   ├── net.rs                  Adresses IPv4 locales et nom du PC
│   ├── capture.rs              Capture xcap, redimensionnement SIMD, JPEG, anti-doublon xxh3
│   ├── host.rs                 Serveur TCP, authentification, envoi aux spectateurs
│   ├── viewer.rs               Client TCP, connexion, réception et décodage JPEG
│   └── update.rs               Vérification GitHub, téléchargement et installation des mises à jour
├── assets/                     Icônes (PNG 32→512, ICO)
├── docs/                       Captures d'écran de l'interface pour le README
├── packaging/
│   ├── linux/                  .desktop, AppRun, configuration nFPM (.deb/.rpm)
│   └── windows/                Script NSIS et LISEZMOI.txt
├── scripts/
│   ├── build-release.sh        Construction des paquets de release
│   └── make_icons.py           Génération des icônes (Pillow)
├── LICENSE                     MIT
└── README.md
```

### Fonctionnement interne

- Un **fil de capture** unique capture l'écran via `xcap::Monitor::video_recorder` (cadence plafonnée et tampons réutilisés sous Windows/macOS), limite la cadence, ignore les images identiques (empreinte xxHash3), réduit l'image si besoin avec `fast_image_resize` (SIMD) et l'encode en JPEG avec `jpeg-encoder` (SIMD). La dernière trame encodée est publiée dans un `Hub` partagé (mutex + variable de condition).
- Un **fil d'écoute** accepte les connexions TCP. Chaque spectateur authentifié reçoit un fil dédié qui attend la trame suivante et l'écrit sur la socket ; un spectateur lent ne bloque donc ni la capture ni les autres spectateurs.
- Côté **spectateur**, un fil dédié gère la connexion, l'authentification, la réception et le **décodage JPEG** en pixels RGB ; il ne conserve que la dernière image décodée (les images intermédiaires sont remplacées si l'interface est en retard) et réveille egui. L'interface convertit directement les pixels RGB en texture GPU et les affiche, sans accumulation de retard.
- **Protocole AirCast** (TCP, entiers en big-endian, port par défaut 47800) :
  ```text
  Client → Hôte :  "AIRC" | version:u16 | code:u32                      (10 octets)
  Hôte → Client :  statut:u8 (0=ok, 1=code incorrect) | longueur_nom:u16 | nom:utf8
  Hôte → Client :  type:u8 (=1) | largeur:u32 | hauteur:u32
                   | séquence:u64 | longueur:u32 | jpeg[...]            (en-tête de 21 octets)
  ```
  La version du protocole est `1`.

## Licence

Distribué sous licence **MIT** — voir [LICENSE](LICENSE).  
Copyright © 2026 Becklig.
