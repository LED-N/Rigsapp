# Contribuer à Rigsapp

[English](CONTRIBUTING.md)

## Essayer un appareil

La plupart des modèles n’ont jamais été essayés pour de vrai : c’est ce qui aide le plus. Quitte l’application de la marque, change un seul réglage, vérifie que l’appareil le suit, puis débranche-le et rebranche-le. Dans une issue, dis quel modèle tu as, ce que tu as changé et ce qui s’est passé. **Réglages → Créer le rapport** écrit un fichier avec les détails techniques, sans ton nom ni aucun numéro de série.

## Les outils

Sur Windows 64 bits : **Git**, **Rust stable MSVC x64** (1.95 minimum, pour l’interface Slint), les outils **Visual Studio C++20** et le **SDK Windows** avec C++/WinRT et `rc.exe`. Node.js sert seulement à écrire les notices d’une version publiée.

Pour regarder l’interface, le mode démo suffit. Il ne lance pas le service et ne touche à aucun appareil :

```powershell
cargo run --locked -p rigsapp-gui -- --demo
```

## Compiler et tester

Depuis la racine du dépôt :

```powershell
powershell -ExecutionPolicy Bypass -File scripts\vb-cable.ps1    # une fois : le micro virtuel à embarquer
powershell -ExecutionPolicy Bypass -File scripts\pawnio.ps1      # une fois : le pilote des ventilateurs à embarquer
cargo build --release --locked -p rigsapp-camera -p rigsapp-fans # avant le reste, qui les embarque
cargo build --release --workspace --locked
powershell -ExecutionPolicy Bypass -File scripts\test.ps1
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
```

Garde ensemble les programmes d’une même compilation : fenêtre, service, moteur des manettes et ligne de commande. Redémarrer le service coupe un instant le micro traité.

## Où se trouve quoi

| Partie | Dossier |
| :--- | :--- |
| Fenêtre | [rigsapp-gui](crates/rigsapp-gui) |
| Ligne de commande | [rigsapp-cli](crates/rigsapp-cli) |
| Service d’arrière-plan, et ses échanges avec la fenêtre | [rigsapp-service](crates/rigsapp-service), [rigsapp-ipc](crates/rigsapp-ipc) |
| Protocoles des appareils | [rigsapp-hid](crates/rigsapp-hid) |
| Ce que sait faire chaque appareil | [rigsapp-devices](crates/rigsapp-devices), et un fichier par appareil dans [devices](devices) |
| Dessins des appareils | [rigsapp-gui/drawings](crates/rigsapp-gui/drawings/README.md) |
| Voix et son | [rigsapp-audio](crates/rigsapp-audio) |
| Webcam | [rigsapp-camera](crates/rigsapp-camera), [rigsapp-backdrop](crates/rigsapp-backdrop) |
| Manettes | [rigsapp-controllers](crates/rigsapp-controllers) |
| Ventilateurs | [rigsapp-fans](crates/rigsapp-fans) |
| Réglages, profils, installation et mises à jour | [rigsapp-core](crates/rigsapp-core), [rigsapp-release](crates/rigsapp-release) |


## Proposer un changement

Pars d’une branche créée depuis la dernière version de `main`, lance les tests, puis ouvre une [pull request](https://github.com/LED-N/Rigsapp/compare). Dis ce que tu as essayé en démo et ce que tu as essayé sur un vrai appareil, et joins une image si l’interface a changé. Le code, les commentaires et les messages de commit sont en anglais. Chaque texte de la fenêtre existe en anglais et en français.

<details>
<summary><strong>Refaire les images du README</strong></summary>
<br>

Ce test parcourt les pages avec les appareils de la démo, sans ouvrir de fenêtre :

```powershell
$env:RIGSAPP_SNAPSHOTS = 'pages'; $env:RIGSAPP_SCALE = '2'; $env:RIGSAPP_LANG = 'fr'
try { cargo test -p rigsapp-gui --locked preview:: -- --test-threads=1 }
finally { Remove-Item Env:RIGSAPP_SNAPSHOTS, Env:RIGSAPP_SCALE, Env:RIGSAPP_LANG }
```

Les images arrivent dans `target/preview/`. Celles du README sont dans [docs/apercu](docs/apercu), un dossier par langue.

</details>
