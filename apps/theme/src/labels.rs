//! Names shown for the theme sections and keys, in Italian and English.
//!
//! A key without a name here (an app's own, say) shows its key turned into words.

use lite_core::Lang;

/// Name of a section (`palette`, `dock`...).
pub fn section(lang: Lang, s: &str) -> String {
    let it = lang == Lang::It;
    let n = match s {
        "themes" => if it { "Temi" } else { "Themes" },
        "palette" => if it { "Colori" } else { "Colors" },
        "style" => if it { "Stile" } else { "Style" },
        "control" => if it { "Controlli" } else { "Controls" },
        "bar" => if it { "Barra" } else { "Bar" },
        "dock" => "Dock",
        "launcher" => if it { "App" } else { "Launcher" },
        "panel" => if it { "Pannelli" } else { "Panels" },
        "power" => if it { "Spegnimento" } else { "Power menu" },
        "chat" => "Chat",
        _ => return words(s),
    };
    n.to_string()
}

/// Name of a key (`dock.radius`...).
pub fn key(lang: Lang, k: &str) -> String {
    let it = lang == Lang::It;
    let n = match k {
        "palette.background" => if it { "Sfondo" } else { "Background" },
        "palette.panel" => if it { "Pannelli" } else { "Panels" },
        "palette.field" => if it { "Campi di testo" } else { "Text fields" },
        "palette.text" => if it { "Testo" } else { "Text" },
        "palette.muted" => if it { "Testo secondario" } else { "Secondary text" },
        "palette.faint" => if it { "Testo tenue" } else { "Faint text" },
        "palette.accent" => if it { "Colore principale" } else { "Accent" },
        "palette.on_accent" => if it { "Testo sul colore principale" } else { "Text on accent" },
        "palette.danger" => if it { "Pericolo" } else { "Danger" },
        "palette.shade" => if it { "Ombra" } else { "Shade" },
        "palette.veil" => if it { "Velo chiaro" } else { "Light veil" },

        "style.radius" => if it { "Arrotondamento pannelli" } else { "Panel corners" },
        "style.control_radius" => if it { "Arrotondamento controlli" } else { "Control corners" },
        "style.text_scale" => if it { "Grandezza testo" } else { "Text size" },
        "style.animation_speed" => if it { "Durata animazioni" } else { "Animation length" },
        "style.shadows" => if it { "Ombre" } else { "Shadows" },
        "style.shadow_strength" => if it { "Intensità ombre" } else { "Shadow strength" },
        "style.edge" => if it { "Bordo pannelli" } else { "Panel edge" },

        "control.hover" => if it { "Evidenziazione" } else { "Highlight" },
        "control.switch_off" => if it { "Interruttore spento" } else { "Switch off" },
        "control.switch_on" => if it { "Interruttore acceso" } else { "Switch on" },
        "control.knob" => if it { "Manopola" } else { "Knob" },
        "control.slider_track" => if it { "Binario cursore" } else { "Slider track" },
        "control.slider_fill" => if it { "Riempimento cursore" } else { "Slider fill" },
        "control.slider_inactive" => if it { "Cursore inattivo" } else { "Slider inactive" },
        "control.separator" => if it { "Separatore" } else { "Separator" },
        "control.field" => if it { "Campo" } else { "Field" },
        "control.field_border" => if it { "Bordo campo" } else { "Field border" },
        "control.field_focus" => if it { "Bordo campo attivo" } else { "Focused field border" },
        "control.cursor" => if it { "Cursore di testo" } else { "Text cursor" },
        "control.selection" => if it { "Selezione" } else { "Selection" },
        "control.button" => if it { "Pulsante" } else { "Button" },
        "control.button_hover" => if it { "Pulsante sotto il mouse" } else { "Button hover" },
        "control.button_text" => if it { "Testo pulsante" } else { "Button text" },
        "control.button_secondary" => if it { "Pulsante secondario" } else { "Secondary button" },
        "control.segment" => if it { "Scelta" } else { "Segment" },
        "control.segment_selected" => if it { "Scelta selezionata" } else { "Selected segment" },
        "control.scrollbar" => if it { "Barra di scorrimento" } else { "Scrollbar" },

        "bar.background" => if it { "Sfondo" } else { "Background" },
        "bar.border" => if it { "Bordo" } else { "Border" },
        "bar.text" => if it { "Ora" } else { "Clock" },
        "bar.date" => if it { "Data" } else { "Date" },
        "bar.icon" => if it { "Icone" } else { "Icons" },
        "bar.icon_off" => if it { "Icone spente" } else { "Icons off" },
        "bar.battery" => if it { "Batteria" } else { "Battery" },
        "bar.battery_low" => if it { "Batteria scarica" } else { "Battery low" },
        "bar.hover" => if it { "Evidenziazione" } else { "Highlight" },
        "bar.open" => if it { "Pannello aperto" } else { "Open panel" },

        "dock.background" => if it { "Sfondo" } else { "Background" },
        "dock.edge" => if it { "Bordo" } else { "Edge" },
        "dock.shadow" => if it { "Ombra" } else { "Shadow" },
        "dock.radius" => if it { "Arrotondamento" } else { "Corners" },
        "dock.separator" => if it { "Separatore" } else { "Separator" },
        "dock.dot" => if it { "Punto app aperta" } else { "Running dot" },
        "dock.dot_focused" => if it { "Punto app attiva" } else { "Focused dot" },
        "dock.hover" => if it { "Evidenziazione" } else { "Highlight" },
        "dock.lift" => if it { "Sollevamento icone" } else { "Icon lift" },
        "dock.hide_delay" => if it { "Attesa prima di nascondere" } else { "Hide delay" },

        "launcher.backdrop" => if it { "Sfondo" } else { "Backdrop" },
        "launcher.search" => if it { "Campo di ricerca" } else { "Search field" },
        "launcher.search_icon" => if it { "Icona di ricerca" } else { "Search icon" },
        "launcher.placeholder" => if it { "Testo di esempio" } else { "Placeholder" },
        "launcher.label" => if it { "Nomi delle app" } else { "App names" },
        "launcher.selected" => if it { "App selezionata" } else { "Selected app" },

        "panel.card" => if it { "Pannello" } else { "Panel" },
        "panel.backdrop" => if it { "Velo dietro i pannelli" } else { "Backdrop" },
        "panel.settings_backdrop" => if it { "Velo dietro le impostazioni" } else { "Settings backdrop" },
        "panel.tile" => if it { "Riquadri" } else { "Tiles" },
        "panel.separator" => if it { "Separatore" } else { "Separator" },
        "panel.icon_on" => if it { "Icona accesa" } else { "Icon on" },
        "panel.icon_off" => if it { "Icona spenta" } else { "Icon off" },
        "panel.title" => if it { "Titoli" } else { "Titles" },
        "panel.label" => if it { "Etichette" } else { "Labels" },
        "panel.section" => if it { "Sezioni" } else { "Sections" },
        "panel.hover" => if it { "Evidenziazione" } else { "Highlight" },
        "panel.icon_dim" => if it { "Parte spenta delle icone" } else { "Dim icon part" },
        "panel.button" => if it { "Pulsanti tondi" } else { "Round buttons" },
        "panel.ring_hover" => if it { "Contorno sotto il mouse" } else { "Hover ring" },
        "panel.pinned" => if it { "App nella dock" } else { "Pinned app" },
        "panel.check" => if it { "Segno di spunta" } else { "Check mark" },

        "power.poweroff" => if it { "Spegni" } else { "Shut down" },

        "chat.background" => if it { "Sfondo" } else { "Background" },
        "chat.header_line" => if it { "Linea dell'intestazione" } else { "Header line" },
        "chat.text" => if it { "Testo" } else { "Text" },
        "chat.user_bubble" => if it { "Tuoi messaggi" } else { "Your messages" },
        "chat.user_text" => if it { "Testo dei tuoi messaggi" } else { "Your message text" },
        "chat.assistant_bubble" => if it { "Risposte" } else { "Replies" },
        "chat.error_bubble" => if it { "Errori" } else { "Errors" },
        "chat.error_text" => if it { "Testo degli errori" } else { "Error text" },
        "chat.code_text" => if it { "Codice" } else { "Code" },
        "chat.code_background" => if it { "Sfondo del codice" } else { "Code background" },
        "chat.inline_code" => if it { "Codice nel testo" } else { "Inline code" },
        "chat.quote_bar" => if it { "Barra delle citazioni" } else { "Quote bar" },
        "chat.rule" => if it { "Linee orizzontali" } else { "Rules" },
        "chat.table_header" => if it { "Intestazione tabelle" } else { "Table header" },
        "chat.table_line" => if it { "Linee tabelle" } else { "Table lines" },
        "chat.link" => if it { "Link" } else { "Links" },
        "chat.link_underline" => if it { "Sottolineatura link" } else { "Link underline" },
        "chat.button_hover" => if it { "Pulsanti sotto il mouse" } else { "Button hover" },
        "chat.copy_button" => if it { "Pulsante copia" } else { "Copy button" },
        "chat.send_off" => if it { "Invio non disponibile" } else { "Send disabled" },
        "chat.chip" => if it { "Modelli" } else { "Model chips" },
        "chat.chip_hover" => if it { "Modello sotto il mouse" } else { "Model chip hover" },
        "chat.toast" => if it { "Avvisi" } else { "Notices" },
        "chat.toast_text" => if it { "Testo degli avvisi" } else { "Notice text" },
        _ => return words(k.rsplit('.').next().unwrap_or(k)),
    };
    n.to_string()
}

/// Name of a theme: the built-in ones are translated, the others keep their own.
pub fn theme_name(lang: Lang, id: &str, name: &str) -> String {
    let it = lang == Lang::It;
    let n = match id {
        "night" => if it { "Notte" } else { "Night" },
        "light" => if it { "Chiaro" } else { "Light" },
        "plain" => if it { "Essenziale" } else { "Plain" },
        _ => return name.to_string(),
    };
    n.to_string()
}

/// Strings of the editor itself.
pub fn ui(lang: Lang, k: &str) -> &'static str {
    let it = lang == Lang::It;
    match k {
        "title" => if it { "Tema" } else { "Theme" },
        "changes" => if it { "modifiche" } else { "changes" },
        "change" => if it { "modifica" } else { "change" },
        "new_name" => if it { "Salva come nuovo tema" } else { "Save as a new theme" },
        "saved" => if it { "Tema salvato" } else { "Theme saved" },
        "palette_refs" => if it { "Dalla tavolozza" } else { "From the palette" },
        "bad_color" => if it { "Colore non valido" } else { "Not a color" },
        _ => "",
    }
}

/// `user_bubble` becomes `User bubble`.
fn words(s: &str) -> String {
    let s = s.replace('_', " ");
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}
