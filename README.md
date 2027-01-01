# AirCast

**Partage d'écran PC à PC sur le réseau local**, écrit en Rust avec une interface graphique native (egui / eframe).  
AirCast est prévu pour **Windows** et **Linux** : un PC diffuse son écran, l'autre le regarde en direct, sans compte, sans serveur et sans passer par Internet.

> AirCast n'est pas compatible avec le protocole AirPlay d'Apple. C'est un outil indépendant de miroir d'écran pour le réseau local.

| Partager | Regarder | Réglages |
| --- | --- | --- |
| ![Onglet Partager](docs/screenshot-partage.png) | ![Onglet Regarder](docs/screenshot-regarder.png) | ![Onglet Réglages](docs/screenshot-reglages.png) |

## Fonctionnalités

- Trois onglets dans une barre latérale : **Partager** (hôte), **Regarder** (spectateur) et **Réglages** (options, raccourcis, mises à jour).
- Capture d'un écran précis (multi-écrans) **ou d'une seule application (fenêtre)**, sous Windows (DXGI/WGC) et Linux (X11, KDE/GNOME Wayland via PipeWire, le portail du bureau et ext-image-copy-capture).
- Réglages de diffusion : fluidité de **5 à 60 images/s** (30 images/s par défaut), qualité JPEG de **30 à 90 %**, résolution maximale (960, 1280, 1600, 1920 px ou originale), port TCP.
- Option **Afficher le curseur de la souris** pour l'inclure dans l'image partagée (écran ou fenêtre).
- **Nom d'appareil personnalisable** : dans **Réglages → Nom de l'appareil**, choisissez le nom affiché aux autres PC (48 caractères au maximum ; vide = nom du système). Il est utilisé pour la découverte UDP et lors de la connexion.
- **Appareils mémorisés (protocole v4)** : après une première connexion par code, l'hôte remet au spectateur un jeton aléatoire et le mémorise ; le spectateur peut ensuite rejoindre cet hôte sans code (bouton **Rejoindre sans code** ou depuis la liste des PC détectés). L'onglet **Réglages** permet à l'hôte de révoquer un appareil et au spectateur d'oublier un hôte. Les hôtes et spectateurs plus anciens restent compatibles grâce au repli automatique du protocole.
- **Contrôle à distance (protocole v5, désactivé par défaut)** : si l'hôte coche **Autoriser le contrôle à distance (souris et clavier)** avant de démarrer le partage, un spectateur récent peut piloter la souris et le clavier de l'hôte depuis la visionneuse ou le plein écran (**Activer le contrôle** / **Reprendre la main**) : déplacement, boutons, molette, touches et raccourcis (y compris `Ctrl+C/X/V`). Disponible sous Windows et sous Linux X11 (extension XTEST) ; indisponible sous Wayland natif. Les entrées sont traitées hors du chemin vidéo et les touches ou boutons encore enfoncés sont relâchés à la déconnexion.
- Option **Partager l'audio du système** : le son du PC hôte (PCM 48 kHz stéréo 16 bits, paquets de 20 ms) est envoyé avec l'image aux spectateurs récents et lu automatiquement. Capture WASAPI en boucle sous Windows, `parec`/`pw-record` sous Linux ; lecture `paplay`/`pacat`/`pw-play`/`aplay` sous Linux, WASAPI sous Windows. Les files audio sont bornées à environ 100 ms de chaque côté et un nouveau spectateur démarre directement sur le son en cours (aucun historique en retard n'est rejoué). L'état de l'audio (actif, désactivé, erreur) est affiché dans la carte **Code de sécurité & Adresse**.
- **Faible latence** : protocole v5 avec accusé de réception par image, paquets audio entrelacés et messages de contrôle découplés du flux vidéo ; l'hôte n'envoie la trame suivante qu'une fois la précédente décodée par le spectateur et saute les images intermédiaires. Rétrocompatible avec les clients et hôtes 1.1.0 à 1.4.3 (repli automatique v5 → v4 → v3 → v2 → v1 ; les anciens spectateurs ne reçoivent jamais d'audio ni de contrôle).
- **Dix thèmes de couleurs** sélectionnables dans **Réglages** : Nordic Dark (Bleu Polaire, par défaut), Amethyst Night (Violet & Néon), Crisp Light (Clair Épuré), Cyber Teal (Cyan & Pétrole), Carbon & Amber (Noir & Orange Électrique), Forest Moss (Vert Émeraude & Sauge), Warm Cream & Navy (Sable & Indigo), Solarized Dark (Bleu Abysse & Turquoise), Dracula / Retro Cyber (Mauve & Rose) et Monochrome Stealth (Gris Acier & Blanc). Le thème choisi est conservé d'une session à l'autre.
- **Découverte automatique** : le spectateur détecte les PC qui partagent leur écran sur le réseau local (UDP 47801), sans saisir d'adresse IP ; la saisie manuelle reste disponible. L'annonce inclut le nom personnalisé de l'appareil et son identifiant stable.
- Code de sécurité à **6 chiffres**, régénérable, et adresse locale copiable en un clic ; les appareils déjà admis peuvent s'authentifier par jeton sans ressaisir le code.
- Plusieurs spectateurs simultanés, chacun recevant toujours la dernière image disponible.
- Les images identiques ne sont pas réenvoyées : un écran statique ne consomme presque rien.
- Statistiques en direct : images/s, débit (kb/s), résolution, nombre de spectateurs et indicateur audio.
- Affichage **plein écran** (bouton, double-clic, `F11`, sortie avec `Échap`).
- **Réglages persistants** : thème de l'interface, partage de l'audio, contrôle à distance, nom d'appareil, fluidité, qualité, résolution, curseur, port, appareils autorisés et hôtes mémorisés sont conservés d'une session à l'autre ; lancement automatique à l'ouverture de session et vérification des mises à jour au démarrage configurables.
- **Raccourcis clavier** : `Ctrl+Maj+S` démarre ou arrête le partage, `Ctrl+H` réduit l'application, `F11` bascule le plein écran de la visionneuse. En contrôle à distance, `Échap` relâche d'abord le contrôle ; en plein écran, `Échap` hors contrôle quitte le plein écran et met fin à la connexion.
- **Mises à jour intégrées** : AirCast vérifie discrètement au démarrage si une nouvelle version est publiée sur GitHub (option désactivable dans **Réglages**) ; un bouton **Mise à jour** apparaît dans l'en-tête et la section **Mise à jour & Système** des Réglages permet de la télécharger et de l'installer.
- Messages d'erreur et interface entièrement en français.
- Interface habillée avec les polices **Public Sans** (titres, menus et textes) et **JetBrains Mono** (codes de sécurité, adresses IP et ports).
- Un seul exécutable, sans dépendance à un navigateur ni à Electron.

## Téléchargement et installation

Les paquets sont publiés dans la page [Releases](../../releases) du dépôt.

| Système | Fichier | Installation |
| --- | --- | --- |
| Windows 10/11 x64 | `AirCast-*-Windows-x64-Setup.exe` | Lancez l'installateur, puis l'application depuis le menu Démarrer ou le bureau. Installation par utilisateur, sans droits administrateur. |
| Windows 10/11 x64 | `AirCast-*-Windows-x64-portable.exe` | Aucune installation : lancez directement l'exécutable. |
| Debian / Ubuntu / Linux Mint | `aircast-pc_*_amd64.deb` | `sudo apt install ./aircast-pc_*_amd64.deb` |
| Fedora / RHEL / openSUSE | `aircast-pc-*-1.x86_64.rpm` | `sudo dnf install ./aircast-pc-*-1.x86_64.rpm` (ou `sudo zypper install ./aircast-pc-*.rpm`) |
| Toutes distributions Linux x64 | `AirCast-*-Linux-x86_64.AppImage` | `chmod +x AirCast-*.AppImage` puis lancez-le. |

Après installation sous Linux, l'application apparaît sous le nom **AirCast** dans le menu des applications.

## Mises à jour

AirCast contacte GitHub au démarrage pour comparer sa version à la dernière version publiée (aucune donnée personnelle n'est envoyée). Vous pouvez désactiver cette vérification dans **Réglages → Options de l'application** ou la relancer à tout moment via **Rechercher des mises à jour**. Lorsqu'une version plus récente est disponible, un bouton **Mise à jour X** apparaît dans l'en-tête ; il ouvre un panneau qui présente les nouveautés et propose de télécharger la mise à jour :

- **Windows (installateur)** : l'installateur de la nouvelle version est téléchargé, lancé silencieusement après la fermeture d'AirCast, puis l'application redémarre.
- **Windows (version portable)** : l'exécutable est remplacé par la nouvelle version, puis AirCast redémarre.
- **Linux (AppImage)** : l'AppImage est remplacée par la nouvelle version, puis AirCast redémarre.
- **Linux (.deb / .rpm)** : le paquet adapté à la distribution est téléchargé dans votre dossier de téléchargements et les instructions d'installation sont affichées.

La vérification et le téléchargement utilisent `curl` (présent sur Windows 10/11 et sur la plupart des distributions Linux), avec repli sur PowerShell ou `wget`. Pour installer la toute première version disposant du bouton de mise à jour, installez manuellement la version 1.1.0 une fois depuis la page des releases.

<img src="docs/screenshot-mise-a-jour.png" alt="Panneau de mise à jour" width="640">

## Utilisation rapide

1. **Sur le PC à partager** : ouvrez AirCast, onglet **Partager** (barre latérale).
   - Dans **Écran & Résolution**, choisissez la source : **Écran complet** ou **Application (fenêtre)** (liste des fenêtres avec bouton **Actualiser**), puis l'écran ou la fenêtre à partager.
   - Réglez la fluidité (30 images/s par défaut, jusqu'à 60), la qualité, la résolution maximale et le port (47800 par défaut). Cochez **Afficher le curseur de la souris**, **Partager l'audio du système** et/ou **Autoriser le contrôle à distance (souris et clavier)** si besoin (le son et le contrôle sont transmis aux spectateurs AirCast 1.4.4 ou plus récents ; ces options se modifient avant de démarrer le partage).
   - Cliquez sur **Démarrer le partage** dans la carte **Code de sécurité & Adresse**.
   - Relevez le **code de sécurité** à 6 chiffres et l'**adresse** affichée (par exemple `192.168.1.20:47800`).
   - Sous Linux Wayland, le bureau peut demander l'autorisation de partager l'écran ou la fenêtre : acceptez-la.
2. **Sur l'autre PC** (sur le même réseau local) : ouvrez AirCast, onglet **Regarder**.
   - Le PC hôte apparaît automatiquement dans **PC détectés sur le réseau local** : cliquez sur **Rejoindre** (ou sur la ligne) pour remplir l'adresse ; si le code est déjà saisi, la connexion démarre immédiatement. Vous pouvez aussi saisir l'adresse affichée dans **Connexion manuelle** (le port `:47800` peut être omis s'il s'agit du port par défaut).
   - Saisissez le code de sécurité et cliquez sur **Se connecter**. L'image apparaît dès que l'écran partagé change et le son est lu automatiquement si l'hôte l'a activé. La mention **Audio actif** confirme la réception des paquets audio ; **Audio indisponible** signale un problème de lecture (survolez pour le détail).
   - Après cette première connexion réussie, l'hôte et l'appareil se mémorisent mutuellement : la prochaine fois, la ligne du PC détecté indique **Appareil mémorisé — connexion sans code** et le bouton **Rejoindre sans code** (ou **Rejoindre sans code** dans **Connexion manuelle**) permet de se connecter directement. Si l'hôte a retiré l'appareil ou si le jeton n'est plus reconnu, ressaisissez simplement le code.
3. **Plein écran** : bouton **Plein écran (F11)** ou double-clic sur la vidéo. `F11` ou `Échap` en sortent ; `Échap` met également fin à la connexion.
4. **Réglages** : l'onglet **Réglages** regroupe le choix du **thème de l'interface** (10 palettes), le **nom de l'appareil** (vide = nom du système), les options générales (curseur, partage de l'audio, lancement automatique à l'ouverture de session, vérification des mises à jour au démarrage), les **appareils mémorisés** (appareils autorisés à rejoindre ce PC et hôtes rejoignables sans code), la liste des raccourcis clavier et la section **Mise à jour & Système** (version installée, recherche de mises à jour). Cliquez sur **Enregistrer** pour confirmer ; les réglages sont également conservés à la fermeture de l'application. **Réinitialiser par défaut** restaure les options d'origine (thème Nordic Dark, 30 images/s, qualité 70 %, résolution 1280 px, port 47800, curseur masqué, audio désactivé, contrôle à distance désactivé, nom d'appareil vide) sans effacer les appareils mémorisés.

### Contrôle à distance

Le contrôle à distance est **désactivé par défaut** et doit être autorisé explicitement sur le PC qui partage :

1. Sur l'hôte, cochez **Autoriser le contrôle à distance (souris et clavier)** dans **Partager → Écran & Résolution** avant de démarrer le partage. L'état du contrôle (autorisé, actif ou indisponible avec la raison) est rappelé dans la carte **Code de sécurité & Adresse**.
2. Sur le spectateur, pendant la diffusion, cliquez sur **Activer le contrôle** (ou sur le même bouton en plein écran). La souris et le clavier agissent alors sur le PC hôte : déplacement et clics dans la zone vidéo, molette verticale et horizontale, touches et modificateurs, raccourcis `Ctrl+C/X/V` transmis à l'hôte. Les touches qui servent à l'interface locale restent locales : `Échap` relâche le contrôle et `F11` bascule le plein écran.
3. Cliquez sur **Reprendre la main** pour rendre la souris et le clavier à votre PC ; les touches et boutons encore enfoncés sont relâchés automatiquement à la sortie du contrôle, à la déconnexion ou si l'hôte coupe le contrôle.

Le contrôle exige le protocole v5 (AirCast 1.4.4 ou plus récent des deux côtés) et n'est pas proposé aux spectateurs plus anciens ni lorsque l'hôte ne l'a pas coché. Sous Linux, l'hôte reçoit les entrées par l'extension X11 **XTEST** : le contrôle fonctionne dans une session X11 et **pas sous Wayland natif** (l'application l'indique dans l'interface). Sous Windows, l'injection passe par `SendInput`/`SetCursorPos` ; les fenêtres élevées (administrateur) ou les invites UAC peuvent ignorer les entrées simulées.

### Thèmes de l'interface

Le thème se choisit dans **Réglages → Thème de l'interface** et s'applique immédiatement à toute l'application (le choix est conservé à l'enregistrement ou à la fermeture) :

| Thème | Palette |
| --- | --- |
| **Nordic Dark** (défaut) | Bleu Polaire — bleu nuit et accent bleu |
| **Amethyst Night** | Violet & Néon — violet profond et accents violet/rose |
| **Crisp Light** | Clair Épuré — gris clair/blanc et accent bleu |
| **Cyber Teal** | Cyan & Pétrole — pétrole sombre et cyan vif |
| **Carbon & Amber** | Noir & Orange Électrique — anthracite et orange |
| **Forest Moss** | Vert Émeraude & Sauge — vert sombre et émeraude |
| **Warm Cream & Navy** | Sable & Indigo — crème clair et bleu marine |
| **Solarized Dark** | Bleu Abysse & Turquoise — bleu océan profond et turquoise |
| **Dracula / Retro Cyber** | Mauve & Rose — violet sombre et rose/magenta |
| **Monochrome Stealth** | Gris Acier & Blanc — noir/gris et accent blanc |

<img src="docs/screenshot-theme-clair.png" alt="Thème Crisp Light" width="640">

### Remarques utiles

- Si le port demandé est déjà occupé, l'hôte essaie automatiquement les 4 ports suivants et affiche le port réellement utilisé.
- Les réglages de capture ne sont modifiables que lorsque le partage est arrêté.
- Les préférences sont enregistrées dans `~/.config/aircast-pc/settings.json` sous Linux et `%APPDATA%\aircast-pc\settings.json` sous Windows. Ce fichier contient aussi l'identifiant de l'appareil, les jetons des appareils autorisés et les jetons des hôtes mémorisés : protégez-le comme un secret. Le lancement automatique crée un fichier `.desktop` dans `~/.config/autostart` sous Linux ou une entrée `AirCastPC` dans le registre Windows (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`).
- **Nom d'appareil** : le nom personnalisé (48 caractères au maximum) remplace le nom du système dans la découverte et lors de la connexion ; laissez le champ vide pour revenir au nom du système. Sous Linux, le nom par défaut provient du nom d'hôte ; sous Windows, du nom de l'ordinateur.
- **Appareils mémorisés** : l'hôte peut retirer un appareil autorisé dans **Réglages → Appareils mémorisés** (son jeton est immédiatement refusé) ; le spectateur peut oublier un hôte de la même carte ou depuis **Connexion manuelle**. Un appareil retiré peut toujours se reconnecter avec le code de sécurité à 6 chiffres, puis est mémorisé à nouveau.
- **Contrôle à distance** : l'hôte doit être sous Windows ou Linux X11 et le contrôle doit être coché avant le démarrage du partage ; sous Linux Wayland natif, l'injection X11 n'est pas disponible. La connexion n'étant pas chiffrée, n'activez le contrôle que sur un réseau de confiance.
- Raccourcis globaux à l'application : `Ctrl+Maj+S` démarre ou arrête le partage, `Ctrl+H` réduit la fenêtre, `F11` passe la visionneuse en plein écran (`Échap` ou `F11` pour en sortir). En contrôle à distance, `Échap` relâche d'abord le contrôle et `F11` bascule le plein écran local.
- Le partage s'arrête et libère le port dès que vous cliquez sur **Arrêter le partage** ou fermez l'application.
- **Curseur** : sous Linux Wayland (KDE Plasma, portail xdg-desktop-portal), le curseur est dessiné par le compositeur lorsque l'option est activée. Sous X11 et Windows, AirCast l'incruste lui-même dans l'image. Certains curseurs matériels ou applications en plein écran exclusif peuvent ne pas être capturés.
- **Audio du système** : l'option est désactivée pendant un partage ; modifiez-la avant de démarrer. Sous Windows, la capture utilise la boucle WASAPI du périphérique de lecture par défaut (aucune installation supplémentaire). Sous Linux, installez les outils PulseAudio ou PipeWire : `pulseaudio-utils` (`parec`, `paplay`, `pacat`) ou `pipewire-bin` (`pw-record`, `pw-play`) ; `parec --device=@DEFAULT_MONITOR@` capture la sortie par défaut et `aplay`/`pacat` servent de repli à la lecture. Le niveau sonore est celui de la sortie système du PC hôte. La latence audio est bornée à quelques centaines de millisecondes grâce aux files courtes et aux tampons de lecture réduits (60 ms sous WASAPI). Les spectateurs antérieurs à la 1.4.0 continuent de recevoir uniquement l'image.
- **Fenêtre** : la capture d'une application est dynamique (elle suit la fenêtre et ses redimensionnements). Si la fenêtre est fermée, le partage affiche une erreur et s'arrête. Sous Wayland, certains compositeurs limitent la liste ou la capture des fenêtres ; dans ce cas, partagez l'écran complet.
- La fluidité réelle dépend du débit réseau, de la puissance du PC et de la source : 30 images/s est un bon compromis, 60 images/s demande un réseau local rapide et une résolution raisonnable.

## Pare-feu

- **Windows** : au premier démarrage d'un partage, AirCast demande l'autorisation de configurer le pare-feu Windows (invitation UAC) et ajoute automatiquement les règles d'entrée pour le port TCP 47800 (et les 4 ports suivants) et le port UDP 47801 pour la découverte, sur tous les profils réseau. Acceptez l'invitation ; en cas de refus, le partage démarre mais les autres PC ne pourront pas s'y connecter. Vous pouvez aussi autoriser `aircast-pc.exe` manuellement dans **Pare-feu Windows Defender → Autoriser une application** (cochez **Privé** et **Public**), ou exécuter dans une invite de commandes **administrateur** :
  ```bat
  netsh advfirewall firewall add rule name=AirCastPC dir=in action=allow protocol=TCP localport=47800-47804 profile=any
  netsh advfirewall firewall add rule name=AirCastPC-Discovery dir=in action=allow protocol=UDP localport=47801 profile=any
  ```
  Si une règle de blocage a été créée lors d'une demande précédente, supprimez-la dans **Pare-feu Windows Defender → Paramètres avancés → Règles de trafic entrant** (ou laissez AirCast le faire automatiquement). Le pare-feu peut aussi demander une autorisation sur le PC spectateur pour le trafic sortant.
- **Linux** : si un pare-feu local est actif (firewalld, ufw…), ouvrez le port TCP utilisé et le port UDP de découverte, par exemple :
  ```bash
  sudo firewall-cmd --add-port=47800/tcp --add-port=47801/udp
  # ou
  sudo ufw allow 47800/tcp
  sudo ufw allow 47801/udp
  ```
  Sans le port UDP 47801, la découverte automatique ne fonctionne pas mais la saisie manuelle de l'adresse reste possible.
- Les deux PC doivent être sur le même réseau local (Wi-Fi ou Ethernet). Certains réseaux d'entreprise ou Wi-Fi « invités » isolent les clients entre eux : le partage ne fonctionnera pas dans ce cas.

## Sécurité

- L'accès au flux est protégé par un code à 6 chiffres (généré aléatoirement au démarrage, régénérable avant de démarrer le partage). Une mauvaise tentative est ralentie de 350 ms côté hôte.
- **Appareils mémorisés** : après une connexion par code, l'hôte remet un jeton aléatoire de 256 bits au spectateur et le mémorise avec le nom de son appareil ; les connexions suivantes présentent ce jeton à la place du code. Un jeton révoqué côté hôte (ou oublié côté spectateur) n'est plus accepté ; le code reste toujours utilisable. Les jetons sont stockés en clair dans le fichier de réglages local, à protéger en conséquence.
- **Contrôle à distance** : il n'est proposé que si l'hôte l'a explicitement autorisé et n'accepte que des événements bornés envoyés par un spectateur authentifié en protocole v5. Les entrées non autorisées sont refusées et les touches ou boutons tenus sont relâchés à la déconnexion.
- **Le flux n'est pas chiffré** (vidéo, audio, code, jetons et événements de contrôle) et le code est transmis en clair sur le réseau local. N'utilisez AirCast que sur un **réseau de confiance** et ne communiquez le code qu'à des personnes de confiance.
- Le serveur écoute sur toutes les interfaces locales : n'exposez pas le port sur Internet.

## Dépannage

| Problème | Pistes |
| --- | --- |
| « Connexion impossible » | Vérifiez que le partage est démarré, que l'adresse et le port sont bons, que les deux PC sont sur le même réseau, et que le **pare-feu du PC qui partage** autorise les connexions entrantes (sous Windows, acceptez l'invitation UAC au démarrage du partage ou vérifiez les règles dans **Pare-feu Windows Defender**). Le sens Windows → Linux exige cette autorisation côté Windows ; le sens Linux → Windows n'en a pas besoin côté Windows. |
| « Code de sécurité incorrect » | Relisez le code affiché sur le PC hôte ; il change si vous cliquez sur **Régénérer** ou relancez le partage. |
| Connexion sans code refusée ou l'appareil n'est plus mémorisé | L'hôte a retiré l'appareil dans **Réglages → Appareils mémorisés**, ses réglages ont été réinitialisés ou son identifiant d'hôte a changé. Reconnectez-vous une fois avec le code de sécurité à 6 chiffres : l'appareil sera mémorisé à nouveau. |
| Le bouton **Activer le contrôle** n'apparaît pas | Vérifiez que l'hôte a coché **Autoriser le contrôle à distance (souris et clavier)** avant de démarrer le partage, que les deux PC utilisent AirCast 1.4.4 ou plus récent et, sous Linux, que l'hôte est dans une session X11 (le contrôle n'est pas disponible sous Wayland natif). |
| Le contrôle à distance ne répond pas | Sous Linux X11, vérifiez que l'extension XTEST est active ; sous Windows, les fenêtres élevées (administrateur) ou les invites UAC peuvent ignorer les entrées simulées. Cliquez sur **Reprendre la main** puis **Activer le contrôle** pour réinitialiser l'état. |
| Capture impossible sous Linux Wayland | Installez `xdg-desktop-portal` et le portail de votre bureau (`xdg-desktop-portal-kde`, `xdg-desktop-portal-gnome`, `xdg-desktop-portal-wlr`…), reconnectez-vous, puis relancez le partage. En cas de doute, testez avec `aircast-pc --probe`. |
| Capture noire | Sous Wayland, vérifiez que l'autorisation de partage a bien été accordée dans la fenêtre du portail. Sous Windows, un jeu ou une application en plein écran exclusif peut gêner la capture ; essayez le mode fenêtré. |
| Le spectateur ne voit rien | L'hôte n'envoie une image que lorsque l'écran change : bougez la souris sur le PC partagé. |
| Le flux s'interrompt après quelques secondes sans mouvement | Ce bogue de la version 1.0.0 est corrigé dans les versions 1.1.0 et ultérieures : installez la mise à jour. |
| « Le partageur a mis fin au partage » juste après la connexion (hôte Windows) | Ce bogue de la version 1.4.1 (socket client non bloquant hérité de l'écouteur sous Windows) est corrigé dans la version 1.4.2 : installez la mise à jour sur le PC qui partage. |
| Le PC hôte n'apparaît pas dans la liste | Vérifiez que le partage est démarré, que les deux PC sont sur le même réseau et que le pare-feu autorise l'UDP 47801. Saisissez l'adresse manuellement si nécessaire. |
| Le nom affiché n'est pas celui attendu | Modifiez **Réglages → Nom de l'appareil** (48 caractères au maximum), enregistrez, puis relancez le partage pour mettre à jour la découverte et les connexions. |
| Curseur absent de l'image | Activez **Afficher le curseur de la souris** avant de démarrer le partage. Sous X11/Windows, le curseur est incrusté au moment de la capture ; sous Wayland, il dépend du compositeur. |
| Fenêtre introuvable ou capture de fenêtre refusée | Sous Linux Wayland, la capture de fenêtres dépend du compositeur. Partagez l'écran complet si la fenêtre n'est pas proposée ou si la capture échoue. |
| Latence élevée ou images saccadées | Le protocole v2/v3 limite la latence en n'envoyant la trame suivante qu'après décodage. Réduisez la résolution maximale, la qualité ou la fluidité, et vérifiez le débit Wi-Fi. |
| Aucun son chez le spectateur | Vérifiez que **Partager l'audio du système** est coché sur l'hôte avant de démarrer le partage, que le spectateur utilise AirCast 1.4.0 ou plus récent, que le volume du PC hôte et du PC spectateur n'est pas coupé et qu'un flux audio est bien lu sur l'hôte. Sous Linux, installez `pulseaudio-utils` ou `pipewire-bin`. |
| Son en retard de plus d'une seconde par rapport à l'image | Ce retard venait de l'historique audio rejoué aux nouveaux spectateurs et de files trop longues en 1.4.0/1.4.1 ; il est corrigé dans la version 1.4.2 (files de 100 ms, démarrage sur le flux courant, tampons WASAPI de 60 ms). Mettez à jour l'hôte et le spectateur. |
| « Audio du système : indisponible » sur l'hôte | Sous Linux, vérifiez la présence de `parec` ou `pw-record` et le bon fonctionnement de PulseAudio/PipeWire (`pactl info`). Sous Windows, vérifiez qu'un périphérique de lecture par défaut est actif. Le partage vidéo continue même si l'audio échoue. |
| « Audio indisponible » chez le spectateur | Le flux audio arrive mais sa lecture a échoué : sous Linux, installez `pulseaudio-utils` (`paplay`) ou `pipewire-bin` (`pw-play`), ou vérifiez qu'`aplay` peut lire le périphérique par défaut. Survolez la mention pour afficher le message d'erreur. |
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

Lancer les tests (protocoles v1 à v5, nom d'appareil, appareils mémorisés, encodage JPEG, hôte/spectateur de bout en bout, contrôle à distance et non-régression de latence sous rafale d'entrées, etc.) :

```bash
cargo test
```

Un test optionnel de rendu hors écran de l'interface (nécessite un backend Vulkan, par exemple Mesa lavapipe) génère des captures des écrans principaux (Partager, Regarder, Réglages, diffusion, plein écran, mise à jour, thème clair) dans `target/ui-shots` :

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
export VERSION=1.4.4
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
│   ├── app.rs                  Interface graphique egui (barre latérale, 3 onglets, thèmes, réglages)
│   ├── theme.rs                Dix palettes de couleurs sélectionnables
│   ├── audio.rs                Capture/lecture de l'audio système (WASAPI, parec/pw-record, paplay…)
│   ├── protocol.rs             Protocole binaire AirCast v1 à v5 (hello, jetons, vidéo JPEG, accusés, audio PCM, contrôle)
│   ├── control.rs              Événements d'entrée, coordonnées normalisées et injection X11/Windows
│   ├── net.rs                  Adresses IPv4 locales et nom du PC
│   ├── settings.rs             Préférences persistantes (audio, contrôle, nom, appareils mémorisés, thème) et lancement automatique
│   ├── discovery.rs            Découverte UDP 47801 des hôtes sur le réseau local
│   ├── cursor.rs               Incrustation du curseur (X11 XFixes, Windows Win32)
│   ├── capture.rs              Capture écran/fenêtre, bornes partagées, redimensionnement SIMD, JPEG, anti-doublon xxh3
│   ├── host.rs                 Serveur TCP, authentification code/jeton, envoi vidéo/audio, injection du contrôle
│   ├── viewer.rs               Client TCP, connexion v5→v1, réception, décodage JPEG, lecture audio, envoi du contrôle
│   └── update.rs               Vérification GitHub, téléchargement et installation des mises à jour
├── vendor/xcap/                xcap 0.11 patché (curseur KDE/portail et capture de fenêtres)
├── assets/                     Icônes (PNG 32→512, ICO), logo source et polices Public Sans / JetBrains Mono
├── docs/                       Captures d'écran de l'interface pour le README
├── packaging/
│   ├── linux/                  .desktop, AppRun, configuration nFPM (.deb/.rpm)
│   └── windows/                Script NSIS et LISEZMOI.txt
├── scripts/
│   ├── build-release.sh        Construction des paquets de release
│   └── make_icons.py           Génération des icônes depuis le logo source (Pillow)
├── LICENSE                     MIT
└── README.md
```

### Fonctionnement interne

- Un **fil de capture** unique capture l'écran via `xcap::Monitor::video_recorder_with_options` (curseur demandé au compositeur sous Wayland, cadence plafonnée et tampons réutilisés sous Windows/macOS) ou une fenêtre via `xcap::Window::capture_image` à la cadence demandée. Il ignore les images identiques (empreinte xxHash3), réduit l'image si besoin avec `fast_image_resize` (SIMD) et l'encode en JPEG avec `jpeg-encoder` (SIMD). Sous X11/Windows, le curseur est incrusté avant l'encodage si l'option est activée. La dernière trame encodée est publiée dans un `Hub` partagé (mutex + variable de condition).
- Un **fil de capture audio** est démarré uniquement si **Partager l'audio du système** est activé. Sous Linux, il lance `parec` sur le moniteur par défaut (repli `pw-record`) et découpe le flux en paquets PCM 16 bits stéréo 48 kHz de 20 ms. Sous Windows, il capture la sortie par défaut par WASAPI en mode boucle (tampon de 60 ms), convertit le format de mixage (fréquence, canaux, entier/flottant) en PCM du protocole et découpe les paquets. Les paquets sont publiés dans une file bornée du `Hub` (5 paquets, soit environ 100 ms, les plus anciens sont abandonnés) ; elle est vidée sans spectateur et chaque spectateur v3 démarre sur la séquence audio courante, sans recevoir l'historique. L'état de la capture (démarrage, actif, indisponible/erreur) est remonté à l'interface.
- Un **fil d'écoute** accepte les connexions TCP. Chaque spectateur authentifié (par code ou, en v4/v5, par jeton d'appareil mémorisé) reçoit un fil dédié : en protocole v3 à v5, l'hôte envoie une trame puis attend l'accusé de réception du spectateur avant d'envoyer la trame la plus récente disponible (les images intermédiaires sont sautées) tout en continuant à envoyer les paquets audio pendant cette attente ; en protocole v2, même contrôle de flux sans audio ; en protocole v1 (anciens spectateurs), les trames sont envoyées au fil de l'eau sans audio. En v5, l'hôte annonce l'état du contrôle (autorisé/actif) et un fil `aircast-client-ack` lit les messages encadrés du spectateur : les accusés de réception alimentent le flux vidéo, tandis que les événements de contrôle sont transférés à un fil d'injection dédié `aircast-input` (thread séparé du chemin critique vidéo/ACK, avec `CaptureBounds` pour convertir les coordonnées normalisées). Les événements sont refusés si le contrôle est désactivé ou non autorisé et les touches/boutons tenus sont relâchés à la déconnexion. Un spectateur lent ne bloque ni la capture ni les autres spectateurs.
- Un **répondeur de découverte** écoute les requêtes UDP sur le port 47801 et répond avec le nom personnalisé de l'appareil, son port TCP et son identifiant stable `host_id`.
- Côté **spectateur**, un fil dédié gère la connexion (négociation v5 → v4 → v3 → v2 → v1 avec repli automatique face aux hôtes plus anciens), l'authentification (code ou jeton mémorisé), la réception, le **décodage JPEG** en pixels RGB et l'envoi des accusés de réception ; il ne conserve que la dernière image décodée (les images intermédiaires sont remplacées si l'interface est en retard) et réveille egui. Les événements de contrôle sont mis en file dans un fil d'écriture unique `aircast-viewer-writer` (`Outgoing::Ack` ou `Outgoing::Control`) afin que l'envoi de contrôle ne bloque jamais la réception ou le décodage vidéo. Les paquets audio v3+ sont poussés dans un lecteur à file bornée (5 paquets, soit environ 100 ms, les paquets les plus anciens sont sautés pour limiter la latence) qui ne démarre le processus ou le flux de lecture qu'au premier paquet reçu : `paplay`/`pacat`/`pw-play`/`aplay` sous Linux, WASAPI sous Windows (tampon de 60 ms). Un second fil écoute les annonces UDP des hôtes. L'interface convertit directement les pixels RGB en texture GPU et les affiche, sans accumulation de retard ; en contrôle à distance elle convertit souris/clavier en coordonnées normalisées et événements v5.
- **Protocole AirCast** (TCP, entiers en big-endian, port par défaut 47800) :
  ```text
  // Versions 1 à 3 :
  Client → Hôte :  "AIRC" | version:u16 | code:u32                      (10 octets)
  // Versions 4 et 5 (authentification par code ou jeton) :
  Client → Hôte :  "AIRC" | version:u16 | mode:u8 (0=code, 1=jeton) | code:u32
                   | longueur_jeton:u16 | jeton:utf8
                   | longueur_nom:u16 | nom_appareil:utf8
  // Réponse v1 à v3 :
  Hôte → Client :  statut:u8 (0=ok, 1=code incorrect) | longueur_nom:u16 | nom:utf8
  // Réponse v4 (v5 ajoute le champ capacités:u8, bit 0 = contrôle autorisé) :
  Hôte → Client :  statut:u8 (0=ok, 1=code incorrect, 2=jeton refusé)
                   | longueur_nom:u16 | nom:utf8
                   | longueur_host_id:u16 | host_id:utf8
                   | longueur_jeton:u16 | jeton:utf8
  // Vidéo, v1 à v5 :
  Hôte → Client :  type:u8 (=1) | largeur:u32 | hauteur:u32
                   | séquence:u64 | longueur:u32 | jpeg[...]            (en-tête de 21 octets)
  // Audio, v3 à v5, entrelacé avec la vidéo :
  Hôte → Client :  type:u8 (=2) | séquence:u64 | longueur:u32
                   | pcm_s16le[...]                                     (en-tête de 13 octets)
  // État du contrôle, v5 :
  Hôte → Client :  type:u8 (=3) | drapeaux:u8 (bit 0=autorisé, bit 1=actif)
  // Client, v2 à v4, après chaque trame décodée :
  Client → Hôte :  séquence:u64                                         (8 octets)
  // Client, v5 : messages encadrés par un type
  Client → Hôte :  type:u8 (=1) | séquence:u64                          (9 octets, ACK)
                   | type:u8 (=2) | événement_de_contrôle[...]
  ```
  La version `1` (sans accusé de réception) reste acceptée par l'hôte et utilisée automatiquement par le spectateur face à un hôte 1.1.0. La version `2` ajoute le contrôle de flux par accusé de réception. La version `3` ajoute l'audio PCM 48 kHz stéréo 16 bits par paquets de 20 ms (960 trames, 3840 octets). La version `4` ajoute l'identifiant d'hôte, les jetons d'appareils mémorisés et le nom de l'appareil spectateur. La version `5` ajoute les capacités de contrôle, l'état autorisé/actif et les événements souris/clavier (coordonnées normalisées 0–65535, boutons, molette par crans de 120, touches et modificateurs) ; les hôtes et spectateurs antérieurs négocient naturellement une version inférieure et ne reçoivent jamais d'audio ni de contrôle.
- **Découverte AirCast** (UDP, port 47801) :
  ```text
  Spectateur → diffusion locale :  "AIRC-DISCOVER-1"
  Hôte → Spectateur :              "AIRC-HOST-1\n{"name":"PC Salon","port":47800,"id":"..."}"
  ```
  Le champ `id` (identifiant stable de l'hôte) et le nom personnalisé sont optionnels pour rester compatibles avec les anciennes versions. L'adresse IP de l'hôte est celle de l'expéditeur UDP ; les hôtes sont oubliés après 5 secondes sans réponse.

## Licence

Distribué sous licence **MIT** — voir [LICENSE](LICENSE).  
Copyright © 2026 Becklig.

Les polices **Public Sans** et **JetBrains Mono** sont distribuées sous licence **SIL Open Font License 1.1** — voir [assets/fonts/PublicSans-OFL.txt](assets/fonts/PublicSans-OFL.txt) et [assets/fonts/JetBrainsMono-OFL.txt](assets/fonts/JetBrainsMono-OFL.txt).
