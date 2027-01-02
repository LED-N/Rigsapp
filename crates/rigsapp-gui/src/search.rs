//! Finding a setting by its name: what the user may type, and the section it leads to. Only what
//! is there now: a page of the navigation, and the device it is about.

use rigsapp_core::language::is_french;
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::{AppWindow, Gear, Search, SearchHit};

/// The most answers shown at once.
const SHOWN: usize = 7;

/// A place in the window: its page and section, its name, and other words it answers to.
struct Entry {
    page: i32,
    section: i32,
    icon: &'static str,
    english: (&'static str, &'static str),
    french: (&'static str, &'static str),
}

const fn entry(
    page: i32,
    section: i32,
    icon: &'static str,
    english: (&'static str, &'static str),
    french: (&'static str, &'static str),
) -> Entry {
    Entry {
        page,
        section,
        icon,
        english,
        french,
    }
}

/// The names are those of the pages; the sections, those of their `SectionBar`.
#[rustfmt::skip]
const ENTRIES: [Entry; 73] = [
    entry(2, 0, "cursor-click", ("Mouse buttons", "assign remap click macro shortcut g-shift sniper"), ("Boutons de la souris", "assigner touche clic macro raccourci g-shift sniper")),
    entry(2, 1, "gauge", ("Mouse sensitivity", "dpi speed polling report rate hz sensor"), ("Sensibilité de la souris", "dpi vitesse fréquence hz capteur")),
    entry(2, 3, "palette", ("Mouse lighting", "color light rgb brightness"), ("Éclairage de la souris", "couleur lumière rgb luminosité")),
    entry(2, 4, "battery-high", ("Mouse battery", "sleep charge standby"), ("Batterie de la souris", "veille charge autonomie")),
    entry(2, 5, "user-square", ("Mouse profiles", "memory onboard"), ("Profils de la souris", "mémoire interne")),
    entry(2, 6, "windows-logo", ("Windows pointer", "acceleration double-click wheel scroll speed driver"), ("Pointeur de Windows", "accélération double-clic molette défilement vitesse pilote")),
    entry(2, 0, "heartbeat", ("Test the mouse", "double click worn polling rate problem"), ("Tester la souris", "double clic usé fréquence problème panne")),
    entry(3, 0, "heartbeat", ("Test the keyboard", "dead key broken problem"), ("Tester le clavier", "touche morte cassée problème panne")),
    entry(6, 0, "heartbeat", ("Test the sticks", "drift controller problem"), ("Tester les joysticks", "drift manette bouge seul problème panne")),
    entry(3, 0, "palette", ("Keyboard lighting", "color light rgb effect brightness rainbow"), ("Éclairage du clavier", "couleur lumière rgb effet luminosité arc-en-ciel")),
    entry(3, 0, "film-strip", ("Photo, GIF or video on the keyboard", "animation film clip picture image color light"), ("Photo, GIF ou vidéo sur le clavier", "animation film image couleur lumière éclairage")),
    entry(13, 0, "palette", ("Ready-made light looks", "theme scene profile mood rgb icue fire storm neon"), ("Ambiances lumineuses", "thème profil décor rgb icue feu orage néon couleurs toutes faites")),
    entry(3, 1, "hand-tap", ("Key response", "depth actuation rapid trigger tap"), ("Réactivité des touches", "profondeur activation rapid trigger tap")),
    entry(3, 2, "keyboard", ("Keyboard keys", "assign remap macro shortcut fn"), ("Touches du clavier", "assigner changer macro raccourci fn")),
    entry(3, 3, "monitor", ("Keyboard screen", "oled clock gif picture"), ("Écran du clavier", "oled horloge heure gif image")),
    entry(3, 5, "floppy-disk", ("Keyboard memory", "profile save onboard"), ("Mémoire du clavier", "profil enregistrer interne")),
    entry(3, 6, "windows-logo", ("Key repeat", "windows delay speed driver"), ("Répétition des touches", "windows délai vitesse pilote")),
    entry(9, 0, "speaker-high", ("Headset sound", "volume voice prompts"), ("Son du casque", "volume annonces vocales")),
    entry(9, 3, "waves", ("Surround sound", "spatial 3d 7.1 sonic dolby dts around"), ("Son surround", "spatial 3d 7.1 sonic dolby dts autour")),
    entry(9, 0, "faders", ("Headset equalizer", "bass treble eq footsteps sound"), ("Égaliseur du casque", "basses aigus eq bruits de pas son")),
    entry(7, 5, "faders", ("Sound equalizer", "bass treble eq headphones output"), ("Égaliseur du son", "basses aigus eq casque sortie")),
    entry(9, 1, "microphone", ("Headset microphone", "sidetone mute hear myself volume"), ("Micro du casque", "retour de voix couper m'entendre volume")),
    entry(9, 2, "battery-high", ("Headset battery", "auto off sleep charge turn off"), ("Batterie du casque", "extinction éteindre veille charge")),
    entry(1, 0, "user-sound", ("My voice", "noise volume bass clarity microphone radio"), ("Ma voix", "bruit volume graves clarté micro radio")),
    entry(1, 1, "mask-happy", ("Voice changer", "robot funny disguise"), ("Voix modifiée", "robot modificateur drôle déguiser")),
    entry(1, 5, "music-notes", ("Soundboard", "sounds play mp3 shortcut"), ("Mes sons", "soundboard jouer mp3 raccourci bruitage")),
    entry(1, 2, "headphones", ("Hear myself in my headset", "live own voice monitor"), ("M’entendre dans mon casque", "en direct ma voix retour")),
    entry(1, 3, "faders", ("Voice effects", "equalizer compressor limiter gate denoise"), ("Effets de la voix", "égaliseur compresseur limiteur réduction bruit")),
    entry(10, 0, "image", ("Webcam background", "blur picture"), ("Arrière-plan de la webcam", "flou fond image")),
    entry(10, 1, "palette", ("Webcam picture", "color contrast saturation brightness style"), ("Image de la webcam", "couleur contraste saturation luminosité style")),
    entry(10, 2, "frame-corners", ("Webcam framing", "zoom mirror follow rotate"), ("Cadrage de la webcam", "zoom miroir suivre tourner")),
    entry(10, 3, "sun", ("Webcam light", "exposure white balance"), ("Lumière de la webcam", "exposition balance des blancs")),
    entry(10, 4, "floppy-disk", ("Webcam presets", "save"), ("Préréglages de la webcam", "enregistrer")),
    entry(6, 0, "game-controller", ("Controller buttons", "assign remap"), ("Boutons de la manette", "assigner changer")),
    entry(6, 1, "joystick", ("Controller sticks", "deadzone joystick curve"), ("Joysticks de la manette", "zone morte stick courbe")),
    entry(12, 0, "squares-four", ("Deck keys", "stream deck icon action"), ("Touches du boîtier", "stream deck icône action")),
    entry(12, 1, "files", ("Deck pages", "stream deck folder"), ("Pages du boîtier", "stream deck dossier")),
    entry(12, 3, "sun", ("Deck brightness", "stream deck screen sleep"), ("Luminosité du boîtier", "stream deck écran veille")),
    entry(
        7,
        0,
        "chat-text",
        ("Voices come first", "duck lower talk discord mixer"),
        ("Les voix passent devant", "baisser parler discord mixeur"),
    ),
    entry(
        7,
        0,
        "sliders-horizontal",
        ("Same level for all", "even loud mixer"),
        ("Même niveau pour tous", "égaliser fort mixeur"),
    ),
    entry(7, 0, "faders", ("Volume of each app", "mixer sound mute spotify game"), ("Volume de chaque application", "mixeur son couper muet spotify jeu")),
    entry(7, 2, "speaker-high", ("Volume of each device", "output microphone speakers"), ("Volume de chaque appareil", "sortie micro haut-parleurs enceintes")),
    entry(7, 3, "headphones", ("Hear an app twice", "copy second output"), ("Double écoute", "copie deuxième sortie")),
    entry(7, 4, "arrows-left-right", ("Move an app to another output", "route sound"), ("Déplacer une appli vers une autre sortie", "router son")),
    entry(8, 0, "cpu", ("Temperatures", "graphics card processor memory hot"), ("Températures", "carte graphique processeur mémoire chauffe matériel")),
    entry(8, 1, "gauge", ("All readings", "sensors usage"), ("Toutes les mesures", "capteurs utilisation")),
    entry(8, 3, "windows-logo", ("Drivers", "windows update newer install"), ("Pilotes", "windows update mettre à jour installer")),
    entry(11, 0, "fan", ("Fan speed", "pump water cooling noise quiet"), ("Vitesse des ventilateurs", "pompe watercooling bruit silencieux refroidissement")),
    entry(14, 0, "desktop-tower", ("Case lighting", "motherboard color rgb light"), ("Couleurs du boîtier", "carte mère lumière rgb éclairage")),
    entry(13, 0, "lightbulb", ("Same light everywhere", "sync color rgb lighting"), ("La même lumière partout", "synchroniser couleur rgb éclairage lumières")),
    entry(4, 0, "user-square", ("Profiles", "game automatic switch"), ("Profils", "jeu automatique basculer")),
    entry(4, 0, "users-three", ("Send my settings to a friend", "share export import file"), ("Envoyer mes réglages à un ami", "partager exporter importer fichier")),
    entry(5, 4, "image", ("Background", "landscape mountains wallpaper plain color theme time hour picture"), ("Arrière-plan", "fond paysage montagne fond d'écran sobre couleur thème heure image")),
    entry(5, 0, "gear", ("Start with Windows", "startup boot"), ("Démarrer avec Windows", "démarrage lancement")),
    entry(
        5,
        0,
        "user-square",
        ("Change profile by itself", "automatic game"),
        ("Changer de profil tout seul", "automatique jeu"),
    ),
    entry(5, 0, "battery-high", ("Batteries in the taskbar", "icon level"), ("Batteries dans la barre des tâches", "icône niveau")),
    entry(5, 0, "microphone", ("Virtual microphone", "cable install"), ("Micro virtuel", "cable installer")),
    entry(5, 0, "globe", ("Language", "english french"), ("Langue", "anglais français")),
    entry(15, 0, "lamp", ("Connected lamps", "philips hue nanoleaf govee elgato key light bridge room bulb strip light"), ("Lampes connectées", "philips hue nanoleaf govee elgato key light pont pièce chambre ampoule bande led lumière")),
    entry(5, 3, "cloud-arrow-down", ("Updates", "version new"), ("Mises à jour", "version nouvelle")),
    entry(5, 0, "lifebuoy", ("Something isn’t working", "report help bug log"), ("Quelque chose ne marche pas", "rapport aide problème bug journal")),
    entry(5, 1, "heartbeat", ("Memory and processor used by Rigsapp", "health ram cpu"), ("Mémoire et processeur pris par Rigsapp", "santé ram")),
    entry(5, 2, "files", ("Copies of my settings", "backup restore"), ("Copies de mes réglages", "sauvegarde restaurer")),
    // What the pages of the other makers' devices have: see `of_device`.
    entry(-1, 0, "cursor-click", ("Buttons and keys", "assign remap macro shortcut"), ("Boutons et touches", "assigner changer macro raccourci")),
    entry(-1, 0, "heartbeat", ("Test it", "double click dead key problem"), ("Tester l’appareil", "double clic touche morte problème panne")),
    entry(-1, 2, "gauge", ("Sensitivity", "dpi speed hz"), ("Sensibilité", "dpi vitesse fréquence hz")),
    entry(-1, 4, "speaker-high", ("Sound", "volume equalizer"), ("Son", "volume égaliseur")),
    entry(-1, 11, "headphones", ("Surround sound", "around spatial sonic dolby"), ("Son autour de moi", "surround spatial sonic dolby")),
    entry(-1, 14, "ear", ("Noise around me", "cancelling anc transparency"), ("Bruit autour", "réduction annulation anc transparence")),
    entry(-1, 5, "microphone", ("Microphone", "sidetone mute"), ("Micro", "retour de voix couper")),
    entry(-1, 6, "palette", ("Lighting", "color light rgb effect brightness"), ("Éclairage", "couleur lumière rgb effet luminosité")),
    entry(-1, 7, "battery-high", ("Battery", "sleep charge turn off"), ("Batterie", "veille charge éteindre")),
    entry(-1, 10, "faders", ("Equalizer", "sound bass treble eq footsteps"), ("Égaliseur", "son basses aigus eq bruits de pas")),
];

pub fn connect(window: &AppWindow) {
    let weak = window.as_weak();
    window.global::<Search>().on_look(move |typed| {
        let Some(window) = weak.upgrade() else { return };
        let devices: Vec<Gear> = window.get_navigation().iter().collect();
        let open = |page| match page {
            4 | 5 | 7 | 8 | 11 | 14 | 15 => true,
            13 => window.global::<crate::LightSync>().get_offered(),
            _ => false,
        };
        let hits = find(&typed, &devices, open);
        window.global::<Search>().set_hits(ModelRc::new(VecModel::from(hits)));
    });
}

/// What another maker's device of this kind may have; its page opens on its first section when
/// this very model has not.
fn of_device(kind: &str, section: i32) -> bool {
    match kind {
        "mouse" => matches!(section, 0 | 2 | 6 | 7),
        "keyboard" => matches!(section, 0 | 6),
        "headset" => matches!(section, 4..=7 | 10 | 11 | 14),
        "microphone" => section == 6,
        _ => false,
    }
}

fn find(typed: &str, devices: &[Gear], open: impl Fn(i32) -> bool) -> Vec<SearchHit> {
    let wanted = plain(typed);
    let wanted: Vec<&str> = wanted.split_whitespace().collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(u32, SearchHit)> = Vec::new();
    let mut offer = |entry: &Entry, page: i32, device: &str| {
        let (name, others) = if is_french() { entry.french } else { entry.english };
        if let Some(rank) = rank(&wanted, name, others, device) {
            found.push((
                rank,
                SearchHit {
                    icon: entry.icon.into(),
                    name: name.into(),
                    device: device.into(),
                    page,
                    section: entry.section,
                },
            ));
        }
    };
    for entry in &ENTRIES {
        if entry.page >= 0 {
            let device = devices.iter().find(|device| device.page == entry.page);
            if device.is_some() || open(entry.page) {
                offer(entry, entry.page, device.map_or("", |device| device.name.as_str()));
            }
        } else {
            let others = devices
                .iter()
                .filter(|device| device.page >= crate::logitech_page::FIRST_PAGE);
            for device in others.filter(|device| of_device(&device.kind, entry.section)) {
                offer(entry, device.page, &device.name);
            }
        }
    }
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, hit)| hit).take(SHOWN).collect()
}

/// How far an entry is from what was typed, 0 being the closest: every word typed must start one
/// of its own.
fn rank(wanted: &[&str], name: &str, others: &str, device: &str) -> Option<u32> {
    let [name, others, device] = [name, others, device].map(plain);
    let starts = |text: &str, word: &str| text.split_whitespace().any(|known| known.starts_with(word));
    let mut far = 0;
    for word in wanted {
        far += if starts(&name, word) {
            0
        } else if starts(&others, word) {
            2
        } else if starts(&device, word) {
            3
        } else {
            return None;
        };
    }
    Some(far)
}

/// In lower case, without accents, a space between the words: "Éclairage" is found by "eclairage".
fn plain(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|letter| match letter {
            'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            letter if letter.is_alphanumeric() => letter,
            _ => ' ',
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(kind: &str, name: &str, page: i32) -> Gear {
        Gear {
            kind: kind.into(),
            name: name.into(),
            page,
            ..Gear::default()
        }
    }

    #[test]
    fn accents_and_capitals_do_not_matter() {
        assert_eq!(plain("Éclairage du clavier"), "eclairage du clavier");
        assert_eq!(rank(&["eclai"], "Éclairage du clavier", "", ""), Some(0));
        assert_eq!(
            rank(&["lumi", "clav"], "Éclairage du clavier", "luminosité", ""),
            Some(2)
        );
        assert_eq!(rank(&["lairage"], "Éclairage", "", ""), None);
        assert_eq!(rank(&["g502"], "Boutons", "", "G502 X"), Some(3));
    }

    #[test]
    fn only_what_is_there_is_offered() {
        let devices = [
            device("mouse", "G502 X", 2),
            device("headset", "G733", crate::logitech_page::FIRST_PAGE),
        ];
        let pages = |typed: &str| -> Vec<(i32, i32)> {
            find(typed, &devices, |page| page == 5)
                .iter()
                .map(|hit| (hit.page, hit.section))
                .collect()
        };
        // The same word in both languages.
        assert_eq!(pages("dpi"), [(2, 1)]);
        assert_eq!(pages("webcam"), []);
        assert_eq!(pages("g733").len(), 7);
        assert_eq!(pages("windows").first(), Some(&(2, 6)));
        assert_eq!(pages("  "), []);
    }
}
