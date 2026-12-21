//! lite-bar-weather: one weather reading into `~/.cache/lite/weather.json`,
//! then exit. lite-bar runs it when its reading is 30 minutes old and the
//! machine is online ([`lite_sys::weather::fetch`]: Open-Meteo, the place from
//! `~/.config/lite/weather.conf` or the time zone).

fn main() {
    match lite_sys::weather::fetch() {
        Ok(_) => {}
        Err(e) => {
            eprintln!("lite-bar-weather: {e}");
            std::process::exit(1);
        }
    }
}
