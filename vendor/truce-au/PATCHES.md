# truce-au 6.3.0, patched for Sonder

Source : crates.io `truce-au` 6.3.0 (copie intégrale, premier commit de ce
dossier), fichiers de licence pris dans le dépôt amont
github.com/truce-audio/truce (Truce License 1.0 : MIT ou Apache-2.0 au choix,
plus un « Rider » qui ne vise que la revente de truce comme framework).
Utilisé via `[patch.crates-io]` dans le `Cargo.toml` du workspace.

## Patch 1 : redimensionnement AUv2 (2026-10-26)

Fichier : `shim/au_v2_view.m`, classe du conteneur AUv2.

Problème constaté dans Logic Pro (Vincent, 26/10) : en amont, le conteneur
NSView remis à l'hôte est figé à la taille d'ouverture de l'éditeur et
ignore tout `setFrameSize:`. Un `request_resize` du plugin agrandit la vue
de l'éditeur à l'intérieur d'un cadre fixe (contenu rogné), et les bords de
la fenêtre de Logic sont sans effet.

Correctif, actif seulement si l'éditeur est redimensionnable
(`gui_can_resize`, lu une fois avant `gui_open`) :
- le conteneur observe `NSViewFrameDidChangeNotification` de la vue de
  l'éditeur et prend sa taille : l'hôte, qui observe la vue du plug-in,
  redimensionne sa fenêtre ;
- un `setFrameSize:` de l'hôte est transmis à `gui_set_size` (bornes
  min/max/ratio appliquées par truce), puis le conteneur adopte la taille
  retenue ;
- `autoresizingMask` largeur/hauteur sur le conteneur ;
- Logic héberge les AUv2 hors processus (AUHostingServiceXPC) et ne voit
  que la vue parente du conteneur dans la fenêtre du service : un
  redimensionnement voulu par le plugin redimensionne cette fenêtre une
  seule fois (`setContentSize:`), la chaîne d'autoredimensionnement suit
  (même principe que le wrapper AUv2 de JUCE).

Éditeurs non redimensionnables : comportement amont inchangé.

Validé dans Logic par Vincent le 26/10 (zoom 75–200 % et poignée : la
fenêtre suit, pas de rognage). Limite : la fenêtre de service de Logic n'a
pas le style « resizable » ; tirer ses bords n'envoie aucun
`setFrameSize:` (journaux du 26/10), donc le redimensionnement par les
bords reste impossible en AUv2 dans Logic.

À proposer en amont (truce-audio/truce).

Voir aussi `vendor/truce-egui/PATCHES.md` (zoom egui).
