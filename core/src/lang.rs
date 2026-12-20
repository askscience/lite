//! Interface language: Italian or English strings, and the bar date.
//!
//! The language comes from `LC_ALL` or `LANG`: English when it starts with `en`,
//! Italian otherwise. Every app of the shell reads its strings here.

use chrono::{DateTime, Datelike, Local};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    It,
    En,
}

impl Lang {
    pub fn from_env() -> Lang {
        let l = std::env::var("LC_ALL")
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var("LANG").ok())
            .unwrap_or_default();
        if l.starts_with("en") { Lang::En } else { Lang::It }
    }

    /// The code used to pick translated names in desktop entries.
    pub fn code(self) -> &'static str {
        match self {
            Lang::It => "it",
            Lang::En => "en",
        }
    }

    /// The string for `key`, or "" for an unknown key.
    pub fn t(self, key: &str) -> &'static str {
        let it = self == Lang::It;
        match key {
            "search" => if it { "Cerca un'app" } else { "Search apps" },
            "nothing" => if it { "Nessuna app trovata" } else { "No apps found" },
            "wifi" => "Wi-Fi",
            "offline" => if it { "Non connesso" } else { "Not connected" },
            "battery" => if it { "Batteria" } else { "Battery" },
            "charging" => if it { "in carica" } else { "charging" },
            "lock" => if it { "Blocca" } else { "Lock" },
            "suspend" => if it { "Sospendi" } else { "Suspend" },
            "logout" => if it { "Esci dalla sessione" } else { "Log out" },
            "reboot" => if it { "Riavvia" } else { "Restart" },
            "poweroff" => if it { "Spegni" } else { "Shut down" },
            "settings" => if it { "Impostazioni" } else { "Settings" },
            "dock" => "Dock",
            "show_dock" => if it { "Mostra la dock" } else { "Show the dock" },
            "intellihide" => if it { "Nascondi quando una finestra la copre" } else { "Hide when a window covers it" },
            "icon_size" => if it { "Dimensione icone" } else { "Icon size" },
            "small" => if it { "Piccole" } else { "Small" },
            "medium" => if it { "Medie" } else { "Medium" },
            "large" => if it { "Grandi" } else { "Large" },
            "background" => if it { "Sfondo" } else { "Background" },
            "wp0" => if it { "Notte" } else { "Night" },
            "wp1" => if it { "Alba" } else { "Dawn" },
            "wp2" => if it { "Bosco" } else { "Forest" },
            "dock_apps" => if it { "App nella dock" } else { "Apps in the dock" },
            _ => "",
        }
    }

    /// Short date for the bar: "sab 19 dic" or "Sat Dec 19".
    pub fn date(self, d: &DateTime<Local>) -> String {
        const IT_D: [&str; 7] = ["lun", "mar", "mer", "gio", "ven", "sab", "dom"];
        const IT_M: [&str; 12] = ["gen", "feb", "mar", "apr", "mag", "giu", "lug", "ago", "set", "ott", "nov", "dic"];
        const EN_D: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
        const EN_M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        let wd = d.weekday().num_days_from_monday() as usize;
        let m = d.month0() as usize;
        match self {
            Lang::It => format!("{} {} {}", IT_D[wd], d.day(), IT_M[m]),
            Lang::En => format!("{} {} {}", EN_D[wd], EN_M[m], d.day()),
        }
    }
}
