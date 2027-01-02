# Guide de Rigsapp

Une seule application Windows, légère, pour régler ta souris, ton clavier, ton casque, ton micro, ta webcam, tes manettes, tes ventilateurs et tes lumières, quelle que soit la marque. Pour Windows 10 et 11, 64 bits.

## Pour commencer

Lance l’installateur que t’a donné une personne de confiance. Tu y choisis le dossier, le démarrage avec Windows et un raccourci sur le bureau. Rigsapp s’installe pour ton compte Windows seulement, et aucun pilote n’est ajouté sans ton accord. La première fois, il propose le micro virtuel (VB-CABLE), dont tes autres programmes ont besoin pour entendre ta voix améliorée. Tu peux t’en passer.

À gauche, Rigsapp montre tous les appareils branchés : clique sur l’un d’eux pour le régler. En dessous viennent **Lumières**, **Matériel**, **Profils** et **Mixeur**. Le petit bouton en haut du menu le replie, pour laisser plus de place. Le fond prend la couleur de l’appareil que tu regardes ; dans **Réglages**, tu peux choisir un paysage qui suit l’heure de ton PC, un fond sobre ou noir, ton fond d’écran ou une image à toi.

Tu cherches un réglage ? Clique sur la loupe en haut de la fenêtre, ou appuie sur Ctrl+F, puis tape un mot.

Rigsapp continue quand tu fermes la fenêtre. Son icône près de l’horloge la rouvre (clic gauche) ou donne des raccourcis (clic droit). Dans **Réglages**, choisis si Rigsapp démarre avec Windows, et sa langue.

Quitte le logiciel de la marque (G HUB, iCUE, SteelSeries GG…) avant de changer un appareil : deux programmes ne peuvent pas régler le même.

## Enregistrer et annuler

Il n’y a pas de bouton pour enregistrer : chaque changement s’enregistre tout seul. **Annuler mes changements** apparaît après un changement, et remet la page comme elle était quand tu l’as ouverte. Seule exception : ce qu’un clavier garde dans sa propre mémoire s’y enregistre quand tu le demandes.

Certains appareils gardent leurs réglages dans leur mémoire. Quand l’appareil sait dire comment il est réglé, Rigsapp en fait une copie sur ton PC avant le premier changement.

**Pas encore essayé**, à côté du nom d’un appareil, veut dire que personne n’a encore vérifié ce modèle avec Rigsapp. Passe la souris dessus pour en savoir plus.

## Ta voix

La page **Micro** nettoie ta voix, puis l’envoie à tes autres programmes par [VB-CABLE](https://www.vb-cable.com), de VB-Audio. C’est un donationware : toute participation est la bienvenue.

1. S’il manque, clique sur **Installer le micro virtuel**, accepte la demande de Windows, et redémarre le PC si c’est demandé.
2. Choisis ton micro sur la page.
3. Dans ton application vocale ou ton jeu, choisis **CABLE Output** comme micro.

Prends une des voix toutes faites, ou **Faite pour toi** : Rigsapp t’écoute 15 secondes et en prépare une. Tu peux écouter le résultat dans ton casque quand tu veux.

**Voix modifiée** te transforme en écureuil, en monstre, en robot… en un clic. **Ma vraie voix** te rend la tienne. Rigsapp démarre toujours avec ta vraie voix.

**Mes sons** joue tes propres sons dans le micro. Ajoute un fichier, clique pour le jouer, ou donne-lui un raccourci.

## Le son de ton casque

Dans la page **Casque**, ou dans **Mixeur** pour un casque filaire ou des enceintes :

- **Égaliseur** : plus de basses, plus de voix, ou ta propre courbe. Tout ce que tu entends arrive environ 40 ms plus tard : coupe-le pour les jeux rapides. Le son sort dans ton casque. Rigsapp se sert d’une deuxième sortie du PC (un écran, des enceintes) et la garde muette pendant ce temps : si Windows la montre coupée, c’est normal. Quand tu éteins l’égaliseur, tout redevient comme avant.
- **Son surround** : les films et les jeux prévus pour plusieurs enceintes s’entendent tout autour de toi. La musique et les jeux en stéréo ne changent presque pas. Il ne fait rien tant que l’égaliseur est allumé.
- **Micro** : entends ta propre voix, au volume que tu veux.

## Mixeur

**Mixeur** a un volume par application. Celles qui jouent sont en premier, les autres dans **Silencieux pour l’instant**.

- **Discord passe devant** (ou l’application vocale que tu utilises) : les autres baissent quand on te parle, puis remontent.
- **Même niveau pour tous** : les applications les plus fortes redescendent au niveau des autres. Aucune ne monte.
- **Sur deux sorties** : une application s’entend à deux endroits à la fois, dans ton casque et sur tes enceintes par exemple, chacun à son volume (Windows 11). Ça s’arrête quand tu fermes Rigsapp.

Les deux premiers sont éteints au départ, et marchent même fenêtre fermée. Quand tu les éteins, chaque application retrouve son volume.

## Tester un appareil

Sur la page de ta souris, de ton clavier ou de ta manette, le bouton **Tester** dit si l’appareil a un problème.

- **Souris** : clique 20 fois avec chaque bouton. Rigsapp repère un clic qui compte double, signe d’un bouton usé. Un vrai double-clic, même rapide, n’est jamais pris pour une panne. Puis bouge-la vite, pour voir combien de fois par seconde elle répond.
- **Clavier** : appuie sur chaque touche, elle devient verte. Quand tu as fini, **J’ai tout essayé** montre celles qui n’ont pas répondu. Ce que tu tapes ne va nulle part et n’est pas gardé.
- **Manette** : pousse chaque joystick à fond et lâche-le, trois fois. Rigsapp dit s’il ne revient pas au milieu. Dans ce cas, **Régler tout seul** fait ignorer ce mouvement, juste ce qu’il faut pour ce joystick : dans la manette si elle a ce réglage, sinon dans tes jeux par Rigsapp. **Annuler** remet comme avant.

Le test lui-même ne change rien dans l’appareil.

## Manettes

En haut de la page **Manettes**, choisis ta manette. **Dans la manette** règle ce qu’elle garde elle-même, si elle a de tels réglages. **Dans mes jeux** laisse Rigsapp la transformer en celle que tes jeux attendent :

1. Quitte tout autre programme qui change les boutons d’une manette.
2. Dans **Dans mes jeux**, allume l’interrupteur en haut à droite.
3. Dans **Mes jeux voient**, choisis une manette Xbox, une manette PlayStation, ou un clavier et une souris. Les deux premières demandent le pilote [ViGEmBus](https://github.com/nefarius/ViGEmBus).

Pour changer un bouton, clique dessus sur le dessin, puis choisis ce qu’il fait.

Qui passe en premier quand Steam tourne ?

| Choix | Ce qui se passe |
|---|---|
| **Steam en priorité** | Rigsapp laisse la manette tant que Steam tourne, et la reprend quand Steam est vraiment fermé. C’est le choix de départ. |
| **Garder Rigsapp actif** | Rigsapp ne la laisse jamais. Steam peut la lire aussi. |
| **Steam en jeu uniquement** | Rigsapp ne la laisse que pendant un jeu Steam. |

Si un bouton compte deux fois, le jeu voit ta vraie manette et la virtuelle : n’en choisis qu’une dans le jeu.

Chaque jeu peut avoir ses propres boutons. Les bons réglages se mettent quand le jeu passe au premier plan.

## Webcam

La page ne montre que ce que ta webcam sait faire. Une webcam oublie ses réglages quand on la débranche : Rigsapp les retient et les lui rend.

**Arrière-plan** floute ou remplace ce qui est derrière toi, dans tous les programmes, sans changer le nom de ta webcam. Windows demande ton accord une fois, puis Rigsapp essaie la webcam pendant 30 secondes environ. Si l’image ne vient pas, tout redevient comme avant. **Remettre la webcam comme avant** retire l’effet quand tu veux. **Lisser les contours** adoucit le bord de ta silhouette. Aucune image ne quitte ton PC.

**Mes préréglages** garde toute la webcam sous un nom, arrière-plan compris : un clic la remet ainsi.

## Lumières

**Lumières** a trois parties. **Synchronisées** donne la même lumière à tous tes appareils d’un coup : tu choisis qui suit. **Chaque appareil** règle le clavier, la souris, la carte mère, le watercooling et les ventilateurs éclairés, un par un. **Mes lampes** règle tes lampes connectées (Philips Hue, Nanoleaf, Govee), ensemble ou une par une, ou leur donne le même effet qu’à tes appareils.

Pour relier tes lampes : **Ajouter des lampes**, puis **Chercher mes lampes**, et appuie sur le gros bouton rond de ton pont Hue quand la page te le demande. L’application Hue de ton téléphone continue de marcher. **Elles s’éteignent avec le PC** les éteint quand le PC s’arrête ou se met en veille.

Certains effets de clavier suivent tes appuis, le son du PC ou l’écran. Rigsapp ne les lit que pendant cet effet, et n’en garde rien. Si l’anti-triche d’un jeu s’en plaint, choisis un effet qui ne réagit pas aux touches.

Sur un clavier qui a les effets, tu peux aussi mettre une photo, un GIF ou une vidéo sur les touches : page du clavier, **Éclairage**, **Ou une photo, un GIF, une vidéo**. Chaque touche est un gros point de l’image, donc les formes simples et les couleurs franches rendent le mieux. D’un GIF ou d’une vidéo, Rigsapp joue 12 secondes au plus, en boucle.

## Ventilateurs

**Ventilateurs** apparaît si un watercooling ou un boîtier de ventilateurs compatible est branché. Pour les ventilateurs de la carte mère ou d’une carte NVIDIA, pars de la page **Matériel** : Windows demande ton accord une fois, et la carte mère a besoin d’un petit pilote en plus. Si tu joues à Valorant ou sur FACEIT, choisis **Carte graphique seulement** : leur anti-triche peut refuser ce pilote. Tout se retire au même endroit.

Si quelque chose chauffe dangereusement, les ventilateurs que Rigsapp règle passent à fond, quoi que tu aies choisi.

## Batteries

La rubrique **Batterie** d’une souris, d’un casque ou d’un autre appareil sans fil dit combien de temps il tient encore, quand le recharger, et montre ses sept derniers jours. Rigsapp l’apprend en quelques heures d’utilisation. Au bout de trois mois environ, il te dit aussi si la batterie s’use. **Me prévenir à 15 %** t’avertit quand elle est presque vide. Ces mesures restent sur ton PC.

## Profils et partage

Un profil change plusieurs appareils d’un coup : souris, clavier, casque, voix, webcam, lumières, pointeur de Windows. Il peut se mettre tout seul avec les jeux et les programmes que tu choisis, ou tous les jours aux heures que tu veux. Un jeu passe avant l’heure. Pour qu’aucun ne change seul, éteins **Changer de profil tout seul** dans **Réglages**.

**Envoyer mes réglages** prépare un petit fichier pour un ami. Quand tu en reçois un, Rigsapp montre ce qu’il contient et tu choisis ce que tu prends. Tout peut être annulé.

## Pilotes

**Pilote Windows**, sur la page de chaque appareil, montre le pilote en place et peut en chercher un plus récent dans Windows Update. Rigsapp ne touche jamais au micrologiciel.

## Mises à jour et tes données

Dans **Réglages**, **Vérifier maintenant** cherche une nouvelle version. Rigsapp cherche aussi ses mises à jour tout seul, plusieurs fois par jour, et te les propose en haut de la fenêtre : rien ne s’installe sans ton clic. Pour qu’il ne cherche plus, éteins **Chercher les mises à jour**. Après une mise à jour, une petite fenêtre te dit ce qui a changé. Si une nouvelle version ne démarre pas, l’ancienne revient toute seule, et tu peux aussi revenir à la version d’avant.

**Copies** garde tes réglages chaque semaine et avant chaque mise à jour : tu peux remettre une copie si quelque chose s’est perdu. **Santé** montre ce que Rigsapp utilise et ce qui est en marche.

**Créer le rapport** écrit un fichier utile quand un appareil n’est pas reconnu. Il ne contient ni ton nom, ni numéro de série, ni son. C’est toi qui décides à qui l’envoyer.

Tes réglages sont dans `%APPDATA%\Rigsapp`, et les copies de tes appareils dans `%LOCALAPPDATA%\Rigsapp`. Désinstaller Rigsapp les garde, sauf si tu demandes de les effacer.

Le moteur des manettes Steam est adapté de [SteamlessController](https://github.com/ddeverill/SteamlessController). Les licences et les crédits sont dans `NOTICES.txt`, à côté de l’application. Interface réalisée avec [Slint](https://slint.dev/).
