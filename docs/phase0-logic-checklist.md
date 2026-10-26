# Phase 0 : protocole de validation dans Logic Pro

Plugin : **Mastering Proto** (Vincent, AU `aufx MsP0 Vncn`), installé par
`scripts/validate-macos.sh`. Noter pour chaque ligne : OK / KO, version de
Logic, macOS, taille de buffer, et toute anomalie (clic, CPU, crash).

| # | Test | Méthode | Attendu |
|---|------|---------|---------|
| 1 | Détection | Logic > Réglages > Plug-in Manager, "Réinitialiser et réanalyser la sélection" | "Mastering Proto" présent, statut "réussi" |
| 2 | Insertion stéréo | Piste audio stéréo, insert Audio Units > Vincent > Mastering Proto | Son inchangé à 0 dB (null test : inverser la phase d'une copie, résultat silencieux) |
| 3 | Traitement | Gain -6 dB puis +6 dB | Niveau de sortie -6 / +6 dB sur le VU de Logic |
| 4 | GUI répétée | Ouvrir / fermer la fenêtre du plugin 30 fois, pendant la lecture | Aucun blocage, aucun crash, pas de fuite visible (Moniteur d'activité) |
| 5 | Redimensionnement | Agrandir / réduire la fenêtre, écran Retina | Rendu net, pas d'artefact |
| 6 | Automatisation (écriture) | Mode Touch, bouger le gain pendant la lecture | Courbe enregistrée dans Logic |
| 7 | Automatisation (lecture) | Mode Read, courbe en rampe rapide -24 → +24 dB | Pas de clic, le bouton suit la courbe |
| 8 | Bypass | Bypass Logic de l'insert, puis paramètre Bypass du plugin, pendant la lecture | Pas de clic, latence inchangée |
| 9 | Sauvegarde / restauration | Gain à -7,5 dB, sauver, fermer Logic, rouvrir le projet | Gain restauré à -7,5 dB |
| 10 | Bounce offline | Bounce offline vs temps réel du même passage | Fichiers identiques (null test) |
| 11 | Changement de buffer | 32 → 1024 échantillons pendant la lecture | Pas de crash, pas de glitch durable |
| 12 | Changement de sample rate | 44,1 → 48 → 96 → 192 kHz | Pas de crash, gain correct |
| 13 | Instances multiples | 20 instances, automatisation sur plusieurs | Pas de crash, CPU noté |
| 14 | Session longue | Lecture en boucle 30 min avec la GUI ouverte | Pas de crash, pas de dérive CPU/mémoire |
